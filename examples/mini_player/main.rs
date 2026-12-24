//! Command-line player that loads `videourl.dll` and `mpv` at run time. It uses the Windows loader, so
//! on other systems it only says so: `cargo test` builds the examples everywhere.

#[cfg(windows)]
mod player;

#[cfg(windows)]
fn main() {
    player::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("mini_player only runs on Windows");
    std::process::exit(1);
}
