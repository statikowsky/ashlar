# Ashlar for Are.na

A small, fast [Are.na](https://www.are.na) app for the Mac. Free, open source, and yours. Look at it on the [homepage](https://statikowsky.github.io/ashlar/).

![A channel in Ashlar: old prints and drawings in a grid, with the list of the channels at the left](assets/readme.jpg)

- **Native and tiny.** No web page in a window. The download has about 15 MB, and the app starts in a moment.
- **Private.** No tracking, no ads, and no account with us. Your data stays on your computer.
- **Works offline.** If you want, Ashlar keeps a copy of all your channels, with the original files.

## What it does

- Shows your channels, the channels that you follow, and each block in the full window.
- Adds text, links, images and files: paste them, or drop them on a channel.
- Connects blocks to your channels with a few keys, and changes many blocks in one step.
- Finds each block in all your channels while you type: by word, color, shape, type or date.
- Finds images that look the same, the words in images, and images by a description such as `a red gate`. All of this happens on your Mac.
- Plays videos and sound files.
- Has the feed, the notifications, the comments, and Explore.

The [guide](GUIDE.md) has all functions and all keys.

## What you need

- A Mac with an Apple chip (M1 or later) and macOS 12 or later. We test on macOS 15.
- An Are.na account for your own channels. You can open public channels without one. Explore and the search in all of Are.na need Are.na Premium, because Are.na permits them only with that plan.

The code also runs on Windows, but there we do not test each change.

## Get it

[Download Ashlar.zip](https://github.com/statikowsky/ashlar/releases/latest/download/Ashlar.zip) (15 MB), open it, and move Ashlar to your Applications folder.

Ashlar has no certificate from Apple, so macOS blocks its first start. [This page shows the five steps to open it](https://statikowsky.github.io/ashlar/download.html).

At its second start, Ashlar asks if it can look for new versions. You select what it installs, and you do not need the five steps again.

You can also make the app yourself, in some minutes:

1. Install [Rust](https://rustup.rs), and run `xcode-select --install`.
2. Get the code, and run this in its folder:

```sh
./bundle.sh install
```

Ashlar is then in your Applications folder.

## Sign in

1. Open Ashlar and click `Sign in`.
2. Create a [personal access token](https://www.are.na/settings/personal-access-tokens) on Are.na, with the permission `write`. The permission `read` is sufficient if you only want to look.
3. Copy it, and press ⌘V in Ashlar.

Ashlar keeps the token in the Keychain of your Mac. `Ashlar > Sign Out` deletes the token and all local data, also the offline copy. Files that Ashlar did not make stay.

## What goes to the network

| Who | When |
| --- | --- |
| Are.na, and where it keeps its files | Always: Ashlar shows your channels from there |
| YouTube and Vimeo | Only after you click a video of theirs |
| GitHub | One time, only if you turn on `Find images by description`: Ashlar gets the AI model (197 MB) |
| GitHub | One time in a day, only if you permit it: Ashlar looks for a new version, and does not say who you are or which version you have |

There is nothing else. We get no data, and your words in the local search never leave your computer. `Show the Requests to Are.na` in the command palette (⇧⌘P) shows the last requests.

## Help

Did you find an error, or do you miss something? Open an issue here. To change the code, read [DEVELOPING.md](DEVELOPING.md).

## License

[MIT](LICENSE). The licenses of the libraries are in the app, in `Contents/Resources/Licenses.txt`.

Ashlar is by Tame Radical. It uses the public API of Are.na, but it is not a product of Are.na.
