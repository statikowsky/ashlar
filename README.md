# Ashlar

A fast native [Are.na](https://www.are.na) client for macOS and Windows, in Rust with [GPUI](https://gpui.rs).

Status: it shows your channels in a sidebar and each channel as a grid of blocks. It cannot add blocks yet.

## Run

```sh
./dev.sh arena-influences                      # hot reload
cargo run --release -- arena-influences        # full speed
```

The argument is a channel link or a slug. Without one, Ashlar opens the last channel.

## Sign in

Click `Sign in`, create a [personal access token](https://www.are.na/settings/personal-access-tokens) with the permission `read`, copy it, and press ⌘V. Ashlar keeps the token in the macOS Keychain or in the Windows Credential Manager. Without a sign-in, you can open public channels.

`Ashlar > Sign Out` deletes the token and all local data.

For development, `ARENA_TOKEN` replaces the saved token.

## Data

Ashlar asks for the list of your channels, for the 50 blocks around the ones on the screen, and for their images. It shows the local data first, and then asks the server for changes. It keeps the images that you saw, up to 1 GB.

The data is in `~/Library/Application Support/Ashlar`, or in `%LOCALAPPDATA%\Ashlar\Data` on Windows. `ASHLAR_CACHE` sets another folder.

### Offline copy

`Settings > Keep my channels on this computer` copies all blocks of your own channels, with their full JSON, and the images of the grid (800 px). It does not copy original images, attachments, or the channels of other people.

- The bottom of the sidebar shows its progress, and an arrow marks the channel that it copies now. Without the sidebar, the header shows the progress.
- It sends at most 60 requests in a minute, and leaves 30 requests of the limit to the rest of the app.
- After the first time, it copies only the channels that changed. It checks the list each hour, and all pages of each channel once in 7 days.
- Its images do not count for the limit of 1 GB.
- "Off" deletes nothing at once, but the images are then a normal cache. A sign-out deletes the copy, after a question.

The terms of Are.na restrict automated downloads, so do not make this faster or wider without their permission.

## Keys

| Key | Action |
| --- | --- |
| ⌘V | Open the channel link in the clipboard |
| ⌘←, ⌘[ or Esc | Back |
| ⌘B | Show or hide the sidebar |
| ⌘⇧P | Command palette: commands, your channels, and links |
| ⌘, | Settings |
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
