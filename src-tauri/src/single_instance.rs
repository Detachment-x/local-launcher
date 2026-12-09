//! Single-instance enforcement (Windows).
//!
//! The first process owns a named mutex scoped to the user session
//! (`Local\...`). A second process that finds the mutex already taken
//! signals the first one through a named event and exits before it
//! creates any window, so the launcher can never run twice in one
//! session. The mutex and event handles are intentionally kept open for
//! the lifetime of the process; the OS closes them on exit.

use tauri::{AppHandle, Manager};

const MUTEX_NAME: &str = "Local\\local-launcher-single-instance";
const EVENT_NAME: &str = "Local\\local-launcher-show";

const ERROR_ALREADY_EXISTS: u32 = 183;
const WAIT_OBJECT_0: u32 = 0;
const EVENT_MODIFY_STATE: u32 = 0x0002;
const SYNCHRONIZE: u32 = 0x0010_0000;
const INFINITE: u32 = 0xFFFF_FFFF;

type Handle = *mut core::ffi::c_void;

/// Owned by the first instance for its whole lifetime. `release()` is
/// called just before the restart action spawns the replacement
/// process, so the new instance can take the lock instead of being
/// treated as a second instance and exiting.
static mut MUTEX_HANDLE: Handle = std::ptr::null_mut();

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attrs: *mut core::ffi::c_void, initial_owner: i32, name: *const u16) -> Handle;
    fn CreateEventW(
        attrs: *mut core::ffi::c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> Handle;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> Handle;
    fn SetEvent(handle: Handle) -> i32;
    fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
    fn GetLastError() -> u32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Try to become the single instance. Returns false when another
/// instance already owns the named mutex.
pub fn try_acquire() -> bool {
    unsafe {
        // Create the summon event before the mutex so a second instance
        // that loses the race can always signal the first one. The
        // handle is intentionally not closed: it must live for the
        // whole process lifetime, and the OS closes it on exit.
        let _event = CreateEventW(std::ptr::null_mut(), 0, 0, wide(EVENT_NAME).as_ptr());

        let mutex = CreateMutexW(std::ptr::null_mut(), 0, wide(MUTEX_NAME).as_ptr());
        if mutex.is_null() {
            // Lock unavailable: fail open rather than not launching.
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(mutex);
            false
        } else {
            // The first instance keeps the mutex handle open until the
            // process exits (or until `release()` is called before a
            // restart so the replacement process can acquire it).
            MUTEX_HANDLE = mutex;
            true
        }
    }
}

/// Drop the single-instance lock. Used by the restart tray action just
/// before spawning the replacement process; the replacement must be
/// able to acquire the mutex even though this process is still alive.
pub fn release() {
    unsafe {
        if !MUTEX_HANDLE.is_null() {
            CloseHandle(MUTEX_HANDLE);
            MUTEX_HANDLE = std::ptr::null_mut();
        }
    }
}

/// Ask the running instance to show its search window. Called by a
/// second instance right before it exits. Retries briefly to cover the
/// tiny window before the first instance has finished creating the
/// event.
pub fn signal_existing() {
    unsafe {
        let name = wide(EVENT_NAME);
        for _ in 0..40 {
            let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
            if !event.is_null() {
                let _ = SetEvent(event);
                CloseHandle(event);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// First instance: wait for a second launch and summon the search bar.
pub fn spawn_show_listener(app: AppHandle) {
    std::thread::spawn(move || unsafe {
        let name = wide(EVENT_NAME);
        let event = OpenEventW(SYNCHRONIZE, 0, name.as_ptr());
        if event.is_null() {
            return;
        }
        loop {
            if WaitForSingleObject(event, INFINITE) != WAIT_OBJECT_0 {
                break;
            }
            if let Some(w) = app.get_webview_window("main") {
                super::place_search_bar(&app);
                let _ = w.show();
                let _ = w.set_focus();
            }
        }
        CloseHandle(event);
    });
}
