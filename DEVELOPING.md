# Work on Ashlar

You need [Rust](https://rustup.rs); `rust-toolchain.toml` has the version. On a Mac, you also need the command line tools of Xcode (`xcode-select --install`).

```sh
cargo run --release -- arena-influences        # full speed
./dev.sh arena-influences                      # hot reload
./bundle.sh                                    # macOS: target/Ashlar.app
./bundle.sh install                            # macOS: /Applications/Ashlar.app
./bundle.sh zip                                # macOS: target/Ashlar.zip, the download
```

The argument is a channel link or a slug. Without one, Ashlar opens the last channel.

`ARENA_TOKEN` replaces the saved token.

The notes in [AGENTS.md](AGENTS.md) are for AI agents, but they also explain the structure and the rules of the code to people.

## Hot reload

`./dev.sh` needs the `dx` tool in the same version as `subsecond` in `Cargo.lock` (0.7.10). Get it from the [Dioxus release](https://github.com/DioxusLabs/dioxus/releases/tag/v0.7.10) and put it in `.tools/`. It sends usage data; `.tools/dx config set disable-telemetry true` turns that off. A changed function body shows in the running app. A changed struct needs a restart.

## Check

```sh
./check.sh             # format, clippy, tests
./check.sh --measure   # also the start time and the frame times
```

The measurement uses an invisible window that does not take the focus.

## The homepage

`node site/serve.mjs` shows it on this computer. [site/README.md](site/README.md) explains it.

## A new release

1. Set `version` in `Cargo.toml`, run `./check.sh`, and commit.
2. Write what is new in a file, and run `./release.sh <file>`. It makes `Ashlar.zip` and `appcast.xml` in `target/release-files`, both with our signature, and shows the SHA-256.
3. Publish both files with the command that the script shows. Keep their names: the homepage uses the first one, and each Ashlar reads the second one from the newest release.

The updates come from [Sparkle](https://sparkle-project.org). `bundle.sh` downloads it into `.tools/` and puts it into the app, so a build of `cargo` alone has no updates. The secret key is only in the Keychain of the owner, with the account `ashlar`. Without this key, nobody can make a version that Ashlar installs.

## Licenses

`./licenses.py` writes the licenses of all libraries in the app, and `bundle.sh` puts them into it. It stops when a new library has a license that does not fit.
