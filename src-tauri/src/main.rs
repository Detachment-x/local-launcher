// The binary crate must carry the windows_subsystem attribute itself:
// putting it only in lib.rs does NOT apply to the final exe, and the
// released app then runs as a console program with a terminal window
// floating next to it. (That is exactly what happened in v1.0.0.)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    local_launcher_lib::run();
}
