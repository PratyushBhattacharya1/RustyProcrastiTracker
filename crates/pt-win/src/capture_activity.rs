//! Whether Windows reports a camera or microphone in use in the current session.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_QWORD, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::core::{PCWSTR, PWSTR, w};

struct Key(HKEY);

impl Key {
    fn open(parent: HKEY, path: PCWSTR) -> Option<Self> {
        let mut key = HKEY::default();
        // SAFETY: path is nul-terminated and key is a valid output.
        let status = unsafe { RegOpenKeyExW(parent, path, None, KEY_READ, &mut key) };
        (status == ERROR_SUCCESS).then(|| Self(key))
    }

    fn timestamp(&self, name: PCWSTR) -> Option<u64> {
        let mut value = 0u64;
        let mut size = size_of::<u64>() as u32;
        // SAFETY: the output buffer is valid for size bytes and name is nul-terminated.
        let status = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR::null(),
                name,
                RRF_RT_REG_QWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&mut size),
            )
        };
        (status == ERROR_SUCCESS && size as usize == size_of::<u64>()).then_some(value)
    }

    fn has_active_child(&self, include_desktop: bool) -> bool {
        for index in 0.. {
            // Registry key names can contain at most 255 characters.
            let mut name = [0u16; 256];
            let mut size = name.len() as u32;
            // SAFETY: name and size are valid outputs; no optional outputs are requested.
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut size,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            let Some(child) = Self::open(self.0, PCWSTR(name.as_ptr())) else {
                continue;
            };
            if capture_in_use(
                child.timestamp(w!("LastUsedTimeStart")),
                child.timestamp(w!("LastUsedTimeStop")),
            ) {
                return true;
            }
            // Packaged apps have direct entries. Desktop apps are under NonPackaged.
            if include_desktop
                && name[..size as usize]
                    .iter()
                    .copied()
                    .eq("NonPackaged".encode_utf16())
                && child.has_active_child(false)
            {
                return true;
            }
        }
        false
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: each Key owns a successfully opened handle.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn capture_in_use(start: Option<u64>, stop: Option<u64>) -> bool {
    start.is_some_and(|time| time > 0) && stop == Some(0)
}

/// Reads the same usage markers Windows keeps for camera and microphone privacy.
/// Opening these registry keys does not open either device.
pub fn active() -> bool {
    let Some(consent) = Key::open(
        HKEY_CURRENT_USER,
        w!(r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore"),
    ) else {
        return false;
    };
    [w!("webcam"), w!("microphone")]
        .into_iter()
        .filter_map(|name| Key::open(consent.0, name))
        .any(|key| key.has_active_child(true))
}

#[cfg(test)]
mod tests {
    use super::capture_in_use;

    #[test]
    fn only_started_and_unstopped_capture_counts_as_active() {
        assert!(capture_in_use(Some(1), Some(0)));
        assert!(!capture_in_use(Some(0), Some(0)));
        assert!(!capture_in_use(Some(1), Some(2)));
        assert!(!capture_in_use(Some(1), None));
        assert!(!capture_in_use(None, Some(0)));
    }
}
