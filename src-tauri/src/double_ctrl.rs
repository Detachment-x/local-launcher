//! Double-Ctrl to summon the search box (Windows only).
//!
//! This replicates the original launcher's mechanism: the Ctrl key is
//! registered as a system hotkey (`RegisterHotKey` with `MOD_CONTROL`,
//! vk=0), and each press arrives as a `WM_HOTKEY` message. Two presses
//! within a short window (51..379 ms, matching the original) toggle the
//! search bar. No keyboard hook, no polling, no key logging.
//!
//! The hotkey is registered on a dedicated thread with its own message
//! pump: `RegisterHotKey(NULL, ...)` posts `WM_HOTKEY` to the calling
//! thread's queue, so the thread primes its queue, registers the hotkey
//! and then immediately enters a `GetMessageW` loop. Holding Ctrl down
//! only produces one `WM_HOTKEY` (hotkeys do not auto-repeat), so a
//! double press strictly requires press, release, press.

use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Manager};

const WM_HOTKEY: u32 = 0x0312;
const MOD_CONTROL: u32 = 0x0002;
/// Private hotkey id for the Ctrl key. Values 0x0000..0xBFFF are valid.
const DOUBLE_CTRL_HOTKEY_ID: i32 = 0x4C4C;
/// Debounce: presses closer than this are treated as bounce/repeat and
/// rejected (the original rejects intervals below 51 ms).
const DEBOUNCE_MS: u32 = 51;
/// Default upper bound for a double press (the original accepts
/// 51..379 ms; 379 is also the shipped config default).
const DEFAULT_MAX_INTERVAL_MS: u32 = 379;

type HWND = isize;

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

#[link(name = "user32")]
extern "system" {
    fn RegisterHotKey(hwnd: HWND, id: i32, modifiers: u32, vk: u32) -> i32;
    fn UnregisterHotKey(hwnd: HWND, id: i32) -> i32;
    fn GetMessageW(msg: *mut Msg, hwnd: HWND, min: u32, max: u32) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: HWND, min: u32, max: u32, remove: u32) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetTickCount() -> u32;
}

/// Result of feeding one Ctrl press into the double-press detector.
#[derive(Debug, PartialEq, Eq)]
enum PressOutcome {
    /// This press starts (or restarts) the timing window.
    First { last_tick: u32 },
    /// This press completes a double press.
    Double,
}

/// Pure double-press classifier, unit-testable without Windows.
///
/// `last_tick` is the `GetTickCount` value recorded for the previous
/// press, or `None` if this is the first press. `now` is the current
/// `GetTickCount` value. `max_interval_ms` is the configured upper
/// bound (379 ms to match the original).
///
/// A press counts as the second half of a double press only when
/// `51 <= delta <= max_interval_ms`. Faster than 51 ms is debounce
/// (rejected), slower than `max_interval_ms` restarts the window. On a
/// confirmed double press the previous timestamp is deliberately kept
/// (the original's behaviour: a third quick press toggles again).
fn classify_press(
    last_tick: Option<u32>,
    now: u32,
    max_interval_ms: u32,
) -> PressOutcome {
    let max_interval_ms = max_interval_ms.max(DEBOUNCE_MS);
    match last_tick {
        None => PressOutcome::First { last_tick: now },
        Some(last) => {
            let delta = now.wrapping_sub(last);
            // Unsigned arithmetic mirrors the original binary exactly:
            // reject when (delta - 51) > (max - 51), i.e. delta < 51 or
            // delta > max.
            let threshold = max_interval_ms.wrapping_sub(DEBOUNCE_MS);
            if delta.wrapping_sub(DEBOUNCE_MS) > threshold {
                PressOutcome::First { last_tick: now }
            } else {
                PressOutcome::Double
            }
        }
    }
}

struct DoubleCtrlState {
    app: Option<AppHandle>,
    last_tick: Option<u32>,
    max_interval_ms: u32,
}

static STATE: OnceLock<Mutex<DoubleCtrlState>> = OnceLock::new();

fn state() -> &'static Mutex<DoubleCtrlState> {
    STATE.get_or_init(|| {
        Mutex::new(DoubleCtrlState {
            app: None,
            last_tick: None,
            max_interval_ms: DEFAULT_MAX_INTERVAL_MS,
        })
    })
}

fn toggle_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
        } else {
            super::place_search_bar(app);
            let _ = w.show();
            let _ = w.set_focus();
        }
    }
}

/// Register Ctrl as a hotkey and run the message pump that turns
/// `WM_HOTKEY` presses into double-press toggles. Call once at startup
/// when the configured hotkey is `Ctrl+Ctrl`.
pub fn spawn_double_ctrl(app: AppHandle, interval_ms: u64) {
    {
        let mut st = state().lock().unwrap();
        st.app = Some(app);
        // The original uses a fixed 51..379 ms window; honor the config
        // only as the upper bound (default 379) and keep the 51 ms
        // debounce. Clamp to a sane range.
        st.max_interval_ms = interval_ms.clamp(DEBOUNCE_MS as u64, 5000) as u32;
        st.last_tick = None;
    }
    std::thread::spawn(|| unsafe {
        // `RegisterHotKey(NULL, ...)` delivers WM_HOTKEY to this
        // thread's queue, so the queue must exist first and the thread
        // must pump it.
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
        let _ = PeekMessageW(&mut msg, 0, 0, 0, 0);
        // vk=0 with MOD_CONTROL registers "the Ctrl key itself".
        let ok = RegisterHotKey(0, DOUBLE_CTRL_HOTKEY_ID, MOD_CONTROL, 0);
        if ok == 0 {
            eprintln!("double-Ctrl hotkey could not be registered; use the tray icon or another hotkey");
            return;
        }
        loop {
            let ret = GetMessageW(&mut msg, 0, 0, 0);
            if ret <= 0 {
                break;
            }
            if msg.message == WM_HOTKEY && msg.wparam as i32 == DOUBLE_CTRL_HOTKEY_ID {
                let now = GetTickCount();
                let (outcome, app) = {
                    let mut st = state().lock().unwrap();
                    let outcome = classify_press(st.last_tick, now, st.max_interval_ms);
                    if let PressOutcome::First { last_tick } = outcome {
                        st.last_tick = Some(last_tick);
                    }
                    (outcome, st.app.clone())
                };
                if outcome == PressOutcome::Double {
                    if let Some(app) = app {
                        toggle_window(&app);
                    }
                }
            }
        }
        let _ = UnregisterHotKey(0, DOUBLE_CTRL_HOTKEY_ID);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_press_records_tick() {
        assert_eq!(
            classify_press(None, 1000, 379),
            PressOutcome::First { last_tick: 1000 }
        );
    }

    #[test]
    fn double_press_within_window_confirms() {
        // 51..379 ms inclusive is accepted.
        for delta in [51, 100, 379] {
            assert_eq!(
                classify_press(Some(1000), 1000 + delta, 379),
                PressOutcome::Double,
                "delta {delta} ms"
            );
        }
    }

    #[test]
    fn too_fast_is_debounced_and_resets() {
        // Below 51 ms is treated as a new first press.
        assert_eq!(
            classify_press(Some(1000), 1000 + 50, 379),
            PressOutcome::First { last_tick: 1050 }
        );
    }

    #[test]
    fn too_slow_resets_window() {
        assert_eq!(
            classify_press(Some(1000), 1000 + 380, 379),
            PressOutcome::First { last_tick: 1380 }
        );
    }

    #[test]
    fn tick_wraparound_is_handled() {
        // GetTickCount wraps around 2^32; a delta that crosses the wrap
        // must still classify correctly.
        let last = u32::MAX - 20; // effectively 20 ms before wrap
        let now = 30; // 50 ms after wrap -> delta 50? 30 + 21 = 51 actually
        // delta = 30.wrapping_sub(u32::MAX-20) = 30 + 21 = 51
        assert_eq!(classify_press(Some(last), now, 379), PressOutcome::Double);
    }

    #[test]
    fn configured_upper_bound_is_honored() {
        assert_eq!(
            classify_press(Some(1000), 1000 + 600, 1000),
            PressOutcome::Double
        );
        assert_eq!(
            classify_press(Some(1000), 1000 + 1001, 1000),
            PressOutcome::First { last_tick: 2001 }
        );
    }
}

