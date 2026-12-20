use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use flate2::bufread::MultiGzDecoder;

use crate::{
    CURRENT_VERSION, DEFAULT_PREFS, Database, Day, DayStamp, MAGIC, MAX_DEPTH, MAX_TAGS, Node,
    TAG_NAME_LEN, Tag, pref,
};

/// Why a file could not be read.
#[derive(Debug)]
pub enum ReadError {
    Io(io::Error),
    /// The file ended in the middle of the database.
    Truncated,
    /// Written by a newer version of the app than this crate knows (or not a database).
    UnsupportedVersion(i32),
    /// Version 6 and later files carry a magic number, and this one's is wrong.
    BadMagic(i32),
    /// More tags than the C++ app allows, or a negative count.
    BadTagCount(i32),
    /// A negative day or child count.
    BadCount {
        what: &'static str,
        count: i32,
    },
    /// Nodes nested deeper than [`MAX_DEPTH`].
    TooDeep,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Io(e) => write!(f, "could not read the database: {e}"),
            ReadError::Truncated => f.write_str("the database file ends too early"),
            ReadError::UnsupportedVersion(v) => {
                write!(
                    f,
                    "unsupported database version {v} (newest known is {CURRENT_VERSION})"
                )
            }
            ReadError::BadMagic(m) => write!(f, "not a ProcrastiTracker database (magic {m:#x})"),
            ReadError::BadTagCount(n) => write!(f, "bad tag count {n} (at most {MAX_TAGS})"),
            ReadError::BadCount { what, count } => write!(f, "bad {what} count {count}"),
            ReadError::TooDeep => write!(f, "nodes nested deeper than {MAX_DEPTH} levels"),
        }
    }
}

impl std::error::Error for ReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReadError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            ReadError::Truncated
        } else {
            ReadError::Io(e)
        }
    }
}

/// Reads a `.PT` file.
pub fn read_file(path: impl AsRef<Path>) -> Result<Database, ReadError> {
    read_from(File::open(path)?)
}

/// Reads a database from a gzip stream, or from an uncompressed one: zlib's `gzread`,
/// which the C++ app reads with, passes data that doesn't start with the gzip magic
/// through as is.
pub fn read_from(source: impl Read) -> Result<Database, ReadError> {
    let mut buffered = BufReader::new(source);
    let is_gzip = buffered.fill_buf()?.starts_with(&[0x1f, 0x8b]);
    if is_gzip {
        read_uncompressed(BufReader::new(MultiGzDecoder::new(buffered)))
    } else {
        read_uncompressed(buffered)
    }
}

/// Reads a database from its uncompressed bytes. Pass a buffered reader: fields are
/// read a few bytes at a time.
pub fn read_uncompressed(source: impl Read) -> Result<Database, ReadError> {
    let mut r = Reader { inner: source };
    let version = r.i32()?;
    if version > CURRENT_VERSION {
        return Err(ReadError::UnsupportedVersion(version));
    }
    if version >= 6 {
        let magic = r.i32()?;
        if magic != MAGIC {
            return Err(ReadError::BadMagic(magic));
        }
    }
    let mut db = Database {
        version,
        tags: Vec::new(),
        min_filter_seconds: 0,
        fold_level: 1,
        prefs: DEFAULT_PREFS,
        root: Node::default(),
    };
    if version >= 4 {
        read_globals(&mut r, &mut db)?;
        if version == 8 {
            r.skip(24)?;
        }
    }
    db.root = read_tree(&mut r, version)?;
    // The C++ app stops reading after the root, so anything after it is ignored here too.
    Ok(db)
}

/// Mirrors the C++ `loadglobals()`.
fn read_globals<R: Read>(r: &mut Reader<R>, db: &mut Database) -> Result<(), ReadError> {
    let version = db.version;
    let ntags = r.i32()?;
    if !(0..=MAX_TAGS as i32).contains(&ntags) {
        return Err(ReadError::BadTagCount(ntags));
    }
    for _ in 0..ntags {
        let mut name = [0u8; TAG_NAME_LEN];
        r.bytes(&mut name)?;
        let color = r.i32()? as u32;
        db.tags.push(Tag { name, color });
    }
    if version < 6 {
        r.skip(10)?;
    } else {
        db.min_filter_seconds = r.i32()?;
    }
    db.fold_level = r.i32()?;
    if version >= 6 {
        for p in &mut db.prefs[..5] {
            *p = r.i32()?;
        }
        if version >= 10 {
            db.prefs[pref::AWAY] = r.i32()?;
        }
        if version >= 11 {
            if version >= 12 {
                db.prefs[pref::XINPUT_FREQUENCY] = r.i32()?;
                db.prefs[pref::XINPUT] = r.i32()?;
            } else {
                // Version 11 stored whether a controller was connected; the app drops it.
                r.i32()?;
            }
            db.prefs[pref::FOREGROUND_FULLSCREEN] = r.i32()?;
        }
        if version >= 13 {
            db.prefs[pref::AWAY_AUTO] = r.i32()?;
        }
        if version >= 14 {
            db.prefs[pref::DAY_START] = r.i32()?;
        }
    }
    Ok(())
}

/// Reads the node tree without recursion, so a hostile file can't overflow the stack.
fn read_tree<R: Read>(r: &mut Reader<R>, version: i32) -> Result<Node, ReadError> {
    struct Pending {
        node: Node,
        children_left: usize,
    }
    let (node, children_left) = read_node(r, version)?;
    let mut stack = vec![Pending {
        node,
        children_left,
    }];
    loop {
        let top = stack.last_mut().expect("the stack holds at least the root");
        if top.children_left > 0 {
            top.children_left -= 1;
            if stack.len() >= MAX_DEPTH {
                return Err(ReadError::TooDeep);
            }
            let (node, children_left) = read_node(r, version)?;
            stack.push(Pending {
                node,
                children_left,
            });
            continue;
        }
        let done = stack.pop().expect("checked above").node;
        match stack.last_mut() {
            Some(parent) => parent.node.children.push(done),
            None => return Ok(done),
        }
    }
}

/// Reads one node up to its child count, mirroring the C++ `node::load()`.
fn read_node<R: Read>(r: &mut Reader<R>, version: i32) -> Result<(Node, usize), ReadError> {
    let mut node = Node {
        name: r.cstr()?,
        ..Node::default()
    };
    if version <= 1 {
        r.i32()?;
    }
    if version >= 3 {
        node.tag = r.i32()?;
    }
    if version >= 7 {
        node.hidden = r.u8()? != 0;
    }
    let numdays = count(r.i32()?, "day")?;
    // Counts come from the file, so don't let one reserve memory the data can't back.
    node.days.reserve(numdays.min(1024));
    for _ in 0..numdays {
        node.days.push(read_day(r, version)?);
    }
    let numchildren = count(r.i32()?, "child")?;
    node.children.reserve(numchildren.min(1024));
    Ok((node, numchildren))
}

fn read_day<R: Read>(r: &mut Reader<R>, version: i32) -> Result<Day, ReadError> {
    let (day, first_minute) = if version < 5 {
        // A raw SYSTEMTIME: year, month, day of week, day, hour, minute, second, ms.
        let mut st = [0u16; 8];
        for field in &mut st {
            *field = r.u16()?;
        }
        let [year, month, _, day, hour, minute, _, _] = st.map(i32::from);
        (
            DayStamp::pack_unchecked(year, month, day),
            (hour * 60 + minute) as u16,
        )
    } else {
        (DayStamp(r.u16()?), r.u16()?)
    };
    Ok(Day {
        day,
        first_minute,
        active_seconds: r.i32()? as u32,
        semi_idle_seconds: r.i32()? as u32,
        keys: r.i32()?,
        left_clicks: r.i32()?,
        right_clicks: r.i32()?,
        scroll_wheel: r.i32()?,
    })
}

fn count(n: i32, what: &'static str) -> Result<usize, ReadError> {
    usize::try_from(n).map_err(|_| ReadError::BadCount { what, count: n })
}

struct Reader<R> {
    inner: R,
}

impl<R: Read> Reader<R> {
    fn bytes(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_exact(buf)
    }

    fn u8(&mut self) -> io::Result<u8> {
        let mut b = [0u8; 1];
        self.bytes(&mut b)?;
        Ok(b[0])
    }

    fn u16(&mut self) -> io::Result<u16> {
        let mut b = [0u8; 2];
        self.bytes(&mut b)?;
        Ok(u16::from_le_bytes(b))
    }

    fn i32(&mut self) -> io::Result<i32> {
        let mut b = [0u8; 4];
        self.bytes(&mut b)?;
        Ok(i32::from_le_bytes(b))
    }

    fn skip(&mut self, n: u64) -> io::Result<()> {
        let skipped = io::copy(&mut (&mut self.inner).take(n), &mut io::sink())?;
        if skipped < n {
            Err(io::ErrorKind::UnexpectedEof.into())
        } else {
            Ok(())
        }
    }

    /// A NUL-terminated string, without the NUL.
    fn cstr(&mut self) -> io::Result<Vec<u8>> {
        let mut s = Vec::new();
        loop {
            match self.u8()? {
                0 => return Ok(s),
                b => s.push(b),
            }
        }
    }
}
