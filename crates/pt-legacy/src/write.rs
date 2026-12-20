use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;

use crate::{CURRENT_VERSION, Database, Day, MAGIC, MAX_TAGS, Node};

/// Writes a version 14 `.PT` file, gzip-compressed at the fast level the C++ app uses.
pub fn write_file(db: &Database, path: impl AsRef<Path>) -> io::Result<()> {
    let file = write_to(db, BufWriter::new(File::create(path)?))?;
    file.into_inner().map_err(|e| e.into_error())?.sync_all()
}

/// Writes a gzip-compressed version 14 database and hands back the sink.
pub fn write_to<W: Write>(db: &Database, sink: W) -> io::Result<W> {
    // The format is mostly 4-byte fields, and the encoder has a cost per write, so it
    // gets them in larger pieces.
    let mut buffered =
        BufWriter::with_capacity(64 * 1024, GzEncoder::new(sink, Compression::fast()));
    write_uncompressed(db, &mut buffered)?;
    buffered.into_inner().map_err(|e| e.into_error())?.finish()
}

/// Writes a version 14 database without compression, the bytes `gzread` would yield.
/// `db.version` is ignored.
pub fn write_uncompressed(db: &Database, w: &mut impl Write) -> io::Result<()> {
    if db.tags.len() > MAX_TAGS {
        return Err(invalid(format!(
            "{} tags, the format allows {MAX_TAGS}",
            db.tags.len()
        )));
    }
    put_i32(w, CURRENT_VERSION)?;
    put_i32(w, MAGIC)?;
    put_i32(w, db.tags.len() as i32)?;
    for tag in &db.tags {
        w.write_all(&tag.name)?;
        put_i32(w, tag.color as i32)?;
    }
    put_i32(w, db.min_filter_seconds)?;
    put_i32(w, db.fold_level)?;
    for &p in &db.prefs {
        put_i32(w, p)?;
    }
    write_tree(w, &db.root)
}

/// Writes nodes depth first without recursion.
fn write_tree(w: &mut impl Write, root: &Node) -> io::Result<()> {
    write_node(w, root)?;
    let mut stack = vec![root.children.iter()];
    while let Some(children) = stack.last_mut() {
        match children.next() {
            Some(child) => {
                write_node(w, child)?;
                stack.push(child.children.iter());
            }
            None => {
                stack.pop();
            }
        }
    }
    Ok(())
}

/// Writes one node up to its child count, like the C++ `node::save()` with no filter.
fn write_node(w: &mut impl Write, node: &Node) -> io::Result<()> {
    if node.name.contains(&0) {
        return Err(invalid(format!(
            "node name {:?} contains a NUL byte",
            node.name_lossy()
        )));
    }
    w.write_all(&node.name)?;
    w.write_all(&[0])?;
    put_i32(w, node.tag)?;
    w.write_all(&[u8::from(node.hidden)])?;
    put_count(w, node.days.len(), "days")?;
    for day in &node.days {
        write_day(w, day)?;
    }
    put_count(w, node.children.len(), "children")
}

fn write_day(w: &mut impl Write, d: &Day) -> io::Result<()> {
    w.write_all(&d.day.0.to_le_bytes())?;
    w.write_all(&d.first_minute.to_le_bytes())?;
    put_i32(w, d.active_seconds as i32)?;
    put_i32(w, d.semi_idle_seconds as i32)?;
    put_i32(w, d.keys)?;
    put_i32(w, d.left_clicks)?;
    put_i32(w, d.right_clicks)?;
    put_i32(w, d.scroll_wheel)
}

fn put_i32(w: &mut impl Write, v: i32) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn put_count(w: &mut impl Write, n: usize, what: &str) -> io::Result<()> {
    let n =
        i32::try_from(n).map_err(|_| invalid(format!("too many {what} for the format: {n}")))?;
    put_i32(w, n)
}

fn invalid(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}
