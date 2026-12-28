# Ashlar

A fast native [Are.na](https://www.are.na) client for macOS and Windows, in Rust with [GPUI](https://gpui.rs).

Status: first step. It shows public channels as a grid of blocks. It has no sign-in screen and cannot add blocks yet.

## Run

```sh
./dev.sh arena-influences                      # hot reload
cargo run --release -- arena-influences        # full speed
```

The argument is a channel link or a slug. Without one, Ashlar opens the last channel.

For private channels, set `ARENA_TOKEN` to a [personal access token](https://www.are.na/settings/personal-access-tokens).

| Key | Action |
| --- | --- |
| ⌘V | Open the channel link in the clipboard |
| ⌘[ or Esc | Back |
| ⌘+ and ⌘- | Larger and smaller blocks |
| ⌘R | Refresh |
| Space, ⇧Space, Home, End | Scroll |

On Windows, use Ctrl for ⌘. A click on a channel opens it. A click on a block opens it on are.na.

## Hot reload

`./dev.sh` needs the `dx` tool in the same version as `subsecond` in `Cargo.lock` (0.7.10). Get it from the [Dioxus release](https://github.com/DioxusLabs/dioxus/releases/tag/v0.7.10) and put it in `.tools/`. It sends usage data; `.tools/dx config set disable-telemetry true` turns that off. A changed function body shows in the running app. A changed struct needs a restart.

## Check

```sh
./check.sh             # format, clippy, tests
./check.sh --measure   # also the start time and the frame times
```

The measurement uses an invisible window that does not take the focus.
