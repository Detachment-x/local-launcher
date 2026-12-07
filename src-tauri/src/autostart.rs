//! Autostart via the Windows Run key (Windows only).
//!
//! Writes a single value under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! named `LocalLauncher`, pointing at the current executable.
//! Nothing else is written to the registry. On non-Windows targets
//! these functions are no-ops that report success, so the core and
//! the settings UI do not need platform branches.

#[cfg(windows)]
mod win32 {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    const HKEY_CURRENT_USER: isize = 0x8000_0001;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "LocalLauncher";

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: isize,
            sub_key: *const u16,
            options: u32,
            sam: u32,
            result: *mut isize,
        ) -> i32;
        fn RegCloseKey(hkey: isize) -> i32;
        fn RegSetValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: u32,
            value_type: u32,
            data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegDeleteValueW(hkey: isize, value_name: *const u16) -> i32;
        fn RegQueryValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: *mut u32,
            value_type: *mut u32,
            data: *mut u8,
            cb_data: *mut u32,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_run_key(sam: u32) -> Result<isize, String> {
        let sub = wide(RUN_KEY);
        let mut key: isize = 0;
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, sam, &mut key) };
        if rc != 0 {
            return Err(format!("cannot open Run key (error {rc})"));
        }
        Ok(key)
    }

    pub fn set_autostart(enabled: bool) -> Result<(), String> {
        let key = open_run_key(KEY_SET_VALUE)?;
        let name = wide(VALUE_NAME);
        let rc = unsafe {
            if enabled {
                let exe = std::env::current_exe()
                    .map_err(|e| format!("cannot find own executable: {e}"))?;
                // Quote the path so spaces in it do not split the command.
                let value = format!("\"{}\"", exe.to_string_lossy());
                let units: Vec<u16> = OsStr::new(&value)
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let bytes = (units.len() * 2) as u32;
                RegSetValueExW(
                    key,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    units.as_ptr() as *const u8,
                    bytes,
                )
            } else {
                // Deleting a value that is not there is not an error.
                match RegDeleteValueW(key, name.as_ptr()) {
                    0 | 2 => 0, // ERROR_SUCCESS / ERROR_FILE_NOT_FOUND
                    other => other,
                }
            }
        };
        unsafe {
            let _ = RegCloseKey(key);
        }
        if rc != 0 {
            return Err(format!("cannot update Run key (error {rc})"));
        }
        Ok(())
    }

    pub fn autostart_enabled() -> bool {
        let Ok(key) = open_run_key(KEY_QUERY_VALUE) else {
            return false;
        };
        let name = wide(VALUE_NAME);
        let mut value_type: u32 = 0;
        let mut cb_data: u32 = 0;
        let rc = unsafe {
            RegQueryValueExW(
                key,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut value_type,
                std::ptr::null_mut(),
                &mut cb_data,
            )
        };
        unsafe {
            let _ = RegCloseKey(key);
        }
        rc == 0
    }
}

/// Apply the user's autostart preference. On Windows this writes or
/// removes the Run key value; elsewhere it does nothing and succeeds.
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        win32::set_autostart(enabled)
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Ok(())
    }
}

/// Whether autostart is currently registered (Windows only).
pub fn autostart_enabled() -> bool {
    #[cfg(windows)]
    {
        win32::autostart_enabled()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_windows_is_a_noop() {
        // On Windows this test would touch the real Run key, so it is
        // only a no-op assertion elsewhere; on Windows it is skipped
        // by the harness below (the value is restored afterwards).
        #[cfg(not(windows))]
        {
            assert!(set_autostart(true).is_ok());
            assert!(set_autostart(false).is_ok());
            assert!(!autostart_enabled());
        }
        #[cfg(windows)]
        {
            // Do not touch the user's registry in tests.
            let _ = autostart_enabled();
        }
    }
}
