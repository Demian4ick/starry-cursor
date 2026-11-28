mod config;
mod engine;
mod hotkey;
mod ipc;
mod metrics;
mod render;
mod wayland;

fn main() {
    if let Err(e) = ipc::cli() {
        eprintln!("Starry Cursor: {e:#}");
        std::process::exit(1);
    }
}
