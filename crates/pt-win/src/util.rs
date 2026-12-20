//! Small Windows helpers: clocks, strings, message boxes, resources and where the data
//! lives.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use pt_core::Date;
use pt_core::track::LocalTime;
use windows::Win32::Foundation::{HINSTANCE, HWND, SYSTEMTIME};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{MESSAGEBOX_RESULT, MESSAGEBOX_STYLE, MessageBoxW};
use windows::core::{HSTRING, PCWSTR};

/// The title of the app's message boxes.
pub const APP_NAME: &str = "ProcrastiTracker";

/// The main window's class name when `PT_WINDOW_CLASS` doesn't set one. It is the C++
/// app's, so the two never track at the same time.
pub const DEFAULT_WINDOW_CLASS: &str = "PROCRASTITRACKER";

/// Milliseconds since Windows started. Never goes backwards or wraps around.
pub fn tick_ms() -> u64 {
    // SAFETY: no preconditions.
    unsafe { GetTickCount64() }
}

/// The local time now, to the minute.
pub fn local_now() -> LocalTime {
    // SAFETY: no preconditions.
    let st: SYSTEMTIME = unsafe { GetLocalTime() };
    Date::from_ymd(st.wYear.into(), st.wMonth.into(), st.wDay.into())
        .and_then(|date| LocalTime::new(date, st.wHour.into(), st.wMinute.into()))
        .expect("GetLocalTime returns a valid time")
}

/// The executable's module handle, which dialogs and icons are loaded from.
pub fn instance() -> HINSTANCE {
    // SAFETY: a null name asks for the executable's own module, which is always loaded.
    unsafe { GetModuleHandleW(PCWSTR::null()) }
        .expect("the executable's module is loaded")
        .into()
}

/// A resource id as the `PCWSTR` that the resource functions take (`MAKEINTRESOURCE`).
pub fn resource(id: u16) -> PCWSTR {
    PCWSTR(usize::from(id) as *const u16)
}

/// Shows a message box and waits for the user to close it.
pub fn message(owner: Option<HWND>, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    // SAFETY: both strings stay alive for the duration of the call.
    unsafe { MessageBoxW(owner, &HSTRING::from(text), &HSTRING::from(APP_NAME), style) }
}

/// Text from a UTF-16 buffer, up to its first null.
pub fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Cuts `text` to at most `max` bytes, at a character boundary.
pub fn truncate_utf8(text: &mut String, max: usize) {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
}

/// Where the app keeps its data and what its main window is called.
pub struct Config {
    pub data_dir: PathBuf,
    pub window_class: String,
}

impl Config {
    /// From the environment: `PT_DATA_DIR` and `PT_WINDOW_CLASS` override the defaults,
    /// `%APPDATA%\procrastitrackerdbs` (where the C++ app keeps `db.PT`) and
    /// [`DEFAULT_WINDOW_CLASS`]. They let a test or benchmark copy run next to an
    /// installed one. Creates the data folder if needed.
    pub fn from_env() -> Result<Config, String> {
        let window_class = std::env::var("PT_WINDOW_CLASS")
            .ok()
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| DEFAULT_WINDOW_CLASS.to_owned());
        let data_dir = match std::env::var_os("PT_DATA_DIR").filter(|d| !d.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => roaming_app_data()?.join("procrastitrackerdbs"),
        };
        std::fs::create_dir_all(&data_dir)
            .map_err(|e| format!("Can't create the data folder {}: {e}", data_dir.display()))?;
        Ok(Config {
            data_dir,
            window_class,
        })
    }
}

fn roaming_app_data() -> Result<PathBuf, String> {
    // SAFETY: the folder id is a valid GUID, and the returned string is freed with
    // CoTaskMemFree once copied, as SHGetKnownFolderPath requires.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None)
            .map_err(|e| format!("Can't find the AppData folder: {e}"))?;
        let copy = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0 as *const _));
        Ok(PathBuf::from(copy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_convert_and_truncate() {
        let wide: Vec<u16> = "héllo\0junk".encode_utf16().collect();
        assert_eq!(from_wide(&wide), "héllo");
        let mut s = "héllo".to_owned();
        truncate_utf8(&mut s, 2);
        assert_eq!(s, "h");
        truncate_utf8(&mut s, 10);
        assert_eq!(s, "h");
    }
}
