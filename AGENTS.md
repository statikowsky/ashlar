# Ashlar: notes for AI agents

A native Are.na client: Rust, GPUI, macOS and Windows. The owner's priorities are speed of the app and speed of development.

## Structure
- `crates/ashlar-core`: API, SQLite cache, image pipeline, grid math. No UI code, so its tests run in one second. Put logic here when you can.
- `crates/ashlar-app`: the GPUI interface. `browser.rs` is the main view.

## How data moves
1. Each frame, `Browser` tells the `Engine` which pages and images it wants, the most important ones first. The new list replaces the old one, so work that scrolled away stops.
2. The engine's threads read the cache, download, decode and scale. They send `Event`s.
3. Each frame, `Browser::take_events` puts the events into the state and draws them. Do not move this to a gpui task: gpui can delay a task for seconds during a scroll.

## Rules for speed
- No file, network or pixel work on the UI thread.
- A frame costs the same at 50 items and at 50,000 items: touch only the visible rows.
- Show the cached content first, then ask the server. The ETag makes an unchanged page cheap.
- For a change to drawing, scrolling or the start, run `./check.sh --measure` before and after, and report both.

## Rules for tests
- Do not open a normal window in a test: it takes the owner's focus. Use `--ghost`, `--measure` or `--shot`.
- A picture of the UI: `cargo run --features shots --target-dir target/shots -- <slug> --shot out.png`.
- A guest can send 30 API requests in a minute. Do not send requests in a loop.

## Dependencies
- `gpui` and `gpui_platform` have an exact version, because GPUI is not at 1.0.
- The Rust version is in `rust-toolchain.toml`.
