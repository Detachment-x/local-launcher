//! Double-Ctrl to summon the search box (Windows only).
//!
//! A low-level keyboard hook (`WH_KEYBOARD_LL`) watches for two
//! presses of either Ctrl key in quick succession (default 500 ms).
//! The hook never swallows keys: it always calls `CallNextHookEx`.
//! Holding Ctrl down does NOT count twice — only fresh key-down
//! events after a key-up are counted, so key repeat cannot trigger it.
//!
//! The hook runs on its own thread with its own message pump; the
//! toggle itself is done through the Tauri `AppHandle`, which is
//! thread-safe. No keystrokes are recorded or logged.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

const WH_KEYBOARD_LL: i32 = 13;
const WM_KEYDOWN: usize = 0x0100;
const WM_KEYUP: usize = 0x0101;
const WM_SYSKEYDOWN: usize = 0x0104;
const WM_SYSKEYUP: usize = 0x0105;
const VK_LCONTROL: u32 = 0xA2;
const VK_RCONTROL: u32 = 0xA3;
const VK_CONTROL: u32 = 0x11;

type HWND = isize;
type HINSTANCE = isize;

#[repr(C)]
struct KbdLlHookStruct {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    extra_info: usize,
}

#[repr(C)]
struct Msg {
    hwnd: HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
    l_private: u32,
}

extern "system" {
    fn SetWindowsHookExW(id_hook: i32, lpfn: usize, hmod: HINSTANCE, thread_id: u32) -> isize;
    fn CallNextHookEx(hhk: isize, n_code: i32, wparam: usize, lparam: isize) -> isize;
    fn UnhookWindowsHookEx(hhk: isize) -> i32;
    fn GetMessageW(msg: *mut Msg, hwnd: HWND, min: u32, max: u32) -> i32;
    fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
}

struct DoubleCtrlState {
    app: Option<AppHandle>,
    last_press: Option<Instant>,
    ctrl_down: bool,
    interval: Duration,
}

static STATE: OnceLock<Mutex<DoubleCtrlState>> = OnceLock::new();

fn state() -> &'static Mutex<DoubleCtrlState> {
    STATE.get_or_init(|| {
        Mutex::new(DoubleCtrlState {
            app: None,
            last_press: None,
            ctrl_down: false,
            interval: Duration::from_millis(500),
        })
    })
}

fn toggle_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
        } else {
            let _ = w.show();
            let _ = w.set_focus();
        }
    }
}

unsafe extern "system" fn hook_proc(n_code: i32, wparam: usize, lparam: isize) -> isize {
    if n_code >= 0 {
        let kb = &*(lparam as *const KbdLlHookStruct);
        if kb.vk_code == VK_LCONTROL || kb.vk_code == VK_RCONTROL || kb.vk_code == VK_CONTROL {
            let mut st = state().lock().unwrap();
            match wparam {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    if !st.ctrl_down {
                        st.ctrl_down = true;
                        let now = Instant::now();
                        if let Some(last) = st.last_press {
                            if now.duration_since(last) <= st.interval {
                                if let Some(app) = st.app.clone() {
                                    // Drop the lock before touching the window.
                                    drop(st);
                                    toggle_window(&app);
                                    return CallNextHookEx(0, n_code, wparam, lparam);
                                }
                            }
                        }
                        st.last_press = Some(now);
                    }
                }
                WM_KEYUP | WM_SYSKEYUP => {
                    st.ctrl_down = false;
                }
                _ => {}
            }
        }
    }
    CallNextHookEx(0, n_code, wparam, lparam)
}

/// Install the double-Ctrl hook on a dedicated thread (with its own
/// message pump, which a low-level hook requires). Call once at
/// startup when the configured hotkey is `Ctrl+Ctrl`.
pub fn spawn_double_ctrl(app: AppHandle, interval_ms: u64) {
    {
        let mut st = state().lock().unwrap();
        st.app = Some(app);
        st.interval = Duration::from_millis(interval_ms.max(100).min(2000));
        st.last_press = None;
        st.ctrl_down = false;
    }
    std::thread::spawn(|| unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            hook_proc as *const () as usize,
            instance,
            0,
        );
        if hook == 0 {
            eprintln!("double-Ctrl hook could not be installed; use the tray icon or another hotkey");
            return;
        }
        // Message pump: required for the hook to receive events.
        let mut msg = Msg {
            hwnd: 0,
            message: 0,
            wparam: 0,
            lparam: 0,
            time: 0,
            pt_x: 0,
            pt_y: 0,
            l_private: 0,
        };
        loop {
            let ret = GetMessageW(&mut msg, 0, 0, 0);
            if ret <= 0 {
                break;
            }
        }
        let _ = UnhookWindowsHookEx(hook);
    });
}
