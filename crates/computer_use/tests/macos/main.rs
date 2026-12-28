//! Uses real windows on this Mac, mostly small ones of its own, and checks that the person's mouse,
//! front app and window order stay as they are:
//! `cargo test -p computer_use --test macos -- --ignored [part of a name]…`. The cursors need a
//! main thread that takes events, so it doesn't run on Rust's own runner.

#[cfg(target_os = "macos")]
mod live;

fn main() {
    #[cfg(target_os = "macos")]
    live::main();
}
