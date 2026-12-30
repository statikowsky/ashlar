# Ashlar

A fast native [Are.na](https://www.are.na) client for macOS and Windows, in Rust with [GPUI](https://gpui.rs).

Status: it shows your channels in a sidebar, each channel as a grid of blocks, and each block in the full window. It plays uploaded videos and sound files, and on macOS also videos from YouTube and Vimeo. It searches in all your channels, connects blocks to them, adds new blocks and removes blocks. It makes, changes and deletes channels, and changes blocks and their order.

## Run

```sh
./dev.sh arena-influences                      # hot reload
cargo run --release -- arena-influences        # full speed
./bundle.sh                                    # macOS: target/Ashlar.app
./bundle.sh install                            # macOS: /Applications/Ashlar.app
```

The argument is a channel link or a slug. Without one, Ashlar opens the last channel.

The window opens at its last place and with its last size. If its screen is not there now, it opens in the middle of the main screen. After full screen, it opens as a normal window.

On a Mac, Ashlar has the usual menus and keys: ⌘W closes the window and quits, ⌘M puts it into the Dock, ⌘H hides it, and ⌃⌘F fills the screen. `Help > Commands and Keys…` shows all keys.

`Ashlar > About Ashlar`, and the end of the settings, show the version with the number of the build and its day. A plus there means that the build has changes without a commit.

## Sign in

Click `Sign in`, create a [personal access token](https://www.are.na/settings/personal-access-tokens) with the permission `write`, copy it, and press ⌘V. The permission `read` is sufficient if you do not want to change your channels. Ashlar keeps the token in the macOS Keychain or in the Windows Credential Manager. Without a sign-in, you can open public channels.

`Ashlar > Sign Out` deletes the token and all local data.

For development, `ARENA_TOKEN` replaces the saved token.

## Buttons

The buttons are above the sidebar: hide the sidebar, a new channel, the order of the channels, the search and the commands. When the sidebar is hidden, they are at the left of the title. Keep the mouse on a button to see what it does and its key.

The channels have three orders: last changed first, by name, or most blocks first. Ashlar keeps your choice.

Below your channels are the channels that you follow, the last followed one first. A click on `Following` hides or shows them. Ashlar gets their list only when it is on the screen, and it makes no offline copy of these channels. Are.na does not permit apps to follow or unfollow: do that on the website.

A click on the name of a person shows the channels of that person, the last changed one first. The names are in the header of a channel and in the information of a block (`Added by`). You can also paste the link of a profile. A group works the same way.

The button above the grid changes the order of the blocks: the order of the channel, newest first, or oldest first. The time is when somebody connected the block to this channel. Each channel keeps its own order, and nothing changes on Are.na. A new order needs the network, except for a channel that is complete on your computer.

## Blocks

A click on a block opens it in Ashlar, with its information at the right.

- Images: the original. Double-click, pinch, or ⌘ and scroll to enlarge it, and drag it to move it. A GIF moves.
- Texts: the full text with its format. A link opens in the browser.
- Videos and sound files that somebody uploaded (MP4, MOV, WebM, MP3, WAV, OGG and others): click the picture or press Space to play. Nothing plays before that. The local copy plays if there is one; if not, the file comes from the web while it plays.
- Videos from YouTube and Vimeo: click the picture or press Space to play them here. Before that, nothing goes to YouTube or Vimeo. Their player keeps its own controls and has no saved cookies, so it does not know your account. On Windows, a button opens the page in the browser.
- Links and other web pages: the preview, and a button that opens the page in the browser.
- Other files: the preview, and a button that opens a local copy in its app. For a type that is not a document, a picture, a sound or a video, Ashlar only shows the file in its folder: anybody can add a file to an open channel.

`Also in` shows the other channels of the block. It needs one API request, so it comes only when you stay at a block. `and 282 more` opens the full list, and a click on its title closes it. The button next to the title changes the order: the newest or the oldest connection first, by name, the most blocks first, or the last changed one first. Are.na does not have the last three orders, so Ashlar gets all channels for them, and only up to 500.

A right click on an image, in the grid or in an open block, copies the original image for other apps. The copy is a PNG, and a GIF gives its first picture.

### Take blocks to other apps

- ⌘S, or `Save image…` in the menu of a right click, saves the original image or file: of the block below the mouse, or of the open block. The first time, Ashlar offers your folder for downloads. `Show in Finder` in the note shows the new file.
- On a Mac, drag an image or a file from the grid out of the window: to Finder, to a design app or into a mail. If the file is not on your computer, Ashlar gets it first and says when you can drag it again. In your own channels, a drag in the window changes the order, as before.
- ⇧⌘C copies the link of the block below the mouse, or of the open block. If there is none, it copies the link of the channel. `Copy link` is also in the menu of a right click, for blocks and for the channels in the sidebar.
- A link and a text have no file: ⌘S and the drag work only for images and files.

### Feed and notifications

`Feed` and `Notifications` are at the top of the sidebar. They need a sign-in.

- Both are grids. A cell shows the block, the channel or the person, and the line below it says who did it, what, and when: `Eva → Signs · 3 h` is a new connection. A click on a name opens the person or the channel.
- A block opens as in a channel: you can connect it, copy it, and go to the next one.
- Ashlar gets the news only when you open them. A click on `Feed`, or ⌘R, gets the newest ones.
- The number at `Notifications` is how many you did not open. It comes with the check of your account at the start, with ⌘R, and with the check of the offline copy.
- A notification is "read" only after you click it. `Mark all as read` is in the header.

### Comments

The comments are in the information of a block: click `Comments`, or press C. Ashlar gets them only then.

- C also puts the cursor in the field. ⌘↩ sends the comment, and Esc leaves the field.
- With `@` and the name of a person, Are.na tells that person about the comment.
- A text that you did not send stays with its block until you quit Ashlar. If there is no answer from Are.na, the text stays too, and the next try looks first if the comment is there.
- `Delete` is only at your own comments. It asks one time, and nobody can bring back a deleted comment.
- A click on a comment in `Notifications` opens the block with its comments.

### Make and change channels

⌘N, or the `+` button above the sidebar, makes a channel. Give it a title, a description, and who can see it: private (the start value), closed or public. Then it opens, and you can add blocks.

Right-click a channel in the sidebar to change it or to delete it. For the open channel, the commands (⇧⌘P) do the same.

- Before a channel is deleted, you must type its name: Are.na cannot bring it back. Its blocks stay on Are.na, and its original files stay on your computer.
- The panel stays open until Are.na has the change. If Are.na does not accept it, your text is still there.
- Tab goes to the next field, and ⌘Enter saves.

### Add blocks

Open one of your channels, and press ⌘V. Ashlar shows the text, the link, the image or the files from the clipboard, and Enter adds them. You can also drop files on the grid.

- `More channels…`, or ⇧Enter, adds the new block to more than one of your channels.
- Files that you drop go into the open channel at once. To select more channels, drop them on `More channels…`: this area shows while you hold files over the grid.
- A link to an Are.na channel opens this channel, as before.
- Are.na needs some seconds for a link or a file. Until then, the block shows `In process…`.
- ⌘Z takes the new block out of the channel. But the block stays on Are.na without a channel, because Ashlar cannot delete it there.

⇧⌘N opens a panel to write a new text. `More channels…`, or ⇧⌘Enter, adds it to more than one channel. If you press Esc there, your text comes back.

### Change blocks

E, or `Edit…` in the menu of a right click, changes the title, the text and the description of a block. It works only for the blocks that you added: Are.na does not permit it for the others. The change shows in all your channels that have the block.

### Connect

K connects a block to your channels: the block below the mouse, the selected result, or the open block. You can also right-click a block, or use the button in the information of an open block.

- Type a part of the name, and press Enter. The channels that you used last are at the top, and `✓ Connected` marks the channels that have the block.
- To connect to more channels in one step, click the boxes at the right, or press ⇧Enter for each name. Then press Enter. One ⌘Z takes all of them back.
- A name that does not exist gives the row `New channel`. Tab selects who can see it: private (the start value), closed or public.
- To remove a block or a channel from one of your channels, right-click it and select `Remove from …`, or put the mouse on it and press ⌘⌫ (`Del` on Windows). In the panel, select a channel with `✓ Connected` and press ⌥Enter. The block stays on Are.na and in its other channels.

- ⌘Z takes back the last change, and then the ones before it. It goes back only to the start of the app. A removed block goes back to its old place, but with a new date. A new channel stays.
- The change shows at once. If Are.na does not accept it, it goes back, and a note tells the reason. Ashlar does not keep changes for later when there is no network.
- The people who follow you see a new connection to a public or closed channel in their feed. `Show my connections in the feed` in the settings turns this off.

### Select many blocks

- Put the mouse on a block and click its box, or press X. ⇧ and a click also selects a block, and later all blocks up to that one. After the first one, a normal click selects too. ⌘A selects all, and Esc selects nothing.
- `Connect…` (K), `Remove` (⌘⌫), `To the top` and `To the bottom` are in the header then. One ⌘Z takes the full step back.
- It works in a channel, in the results of the search, in the feed, and in the channels of other people. You can remove and move blocks only in your own channels.
- Are.na permits only some changes in a minute: 30 with the Free plan, and 300 in an hour. The screen shows all changes at once, and a line at the bottom says how many did not go. Ashlar waits for the limit and then goes on.
- `Stop` takes back the changes that did not go. Without a connection, nothing goes, and `Try again` sends them again.
- Do not quit Ashlar before the line is gone. It asks one time if you do.

### Change the order

In your own channels, drag a block to another place. A line shows where it goes, and the grid scrolls when you hold the block near its top or its bottom. Esc stops the drag. `Move to the top` and `Move to the bottom` are in the menu of a right click. ⌘Z takes the last move back.

This works only in the `Order of the channel`: the other two orders come from the dates.

GIFs move in the grid too, if you turn on `Always play moving images` in the settings. It is off at the start, because it needs more power.

## Search

⌘F searches in all your channels, from each place in the app. The results come while you type, and it sends nothing to the network: Ashlar searches in its local data. With the offline copy, that is all your blocks. Without it, that is only what you opened before.

⇧⌘F, or the filter button above the grid, opens the search with only the blocks of the open channel. It works for your own channels.

The buttons below the field select a type, a channel, a shape and a color. You can also type:

| Text | Finds |
| --- | --- |
| `poster stone` | Both words, in the title, description, text, link or file name |
| `"dry wall"` | These words together |
| `-chair` | Not this word. It also works for a filter: `-type:gif` |
| `type:gif` | Image, GIF, video, sound, file, link, text, or the extension of a file, such as `type:pdf` |
| `in:stone` | Channels with this in the title. For more words: `in:"dry wall"` |
| `by:ana` | The person who added the block |
| `site:youtube` | Where the block comes from |
| `color:red` | Images with much red. Red, orange, yellow, green, blue, purple, pink, brown, grey, black or white |
| `shape:tall` | Wide, tall or square |
| `after:2026-05` | Added in May 2026 or later. `before:` is the opposite |

Accents and capital letters do not matter: `casa` finds `Čaša`. A block that is in more than one of your channels shows once, with the number of the other channels.

### Explore and the search in all of Are.na

`Explore` in the sidebar shows the blocks and channels of all of Are.na, the newest first. It needs Are.na Premium, because Are.na lets apps search only with that plan.

- The buttons below the field show only one type, such as images or channels. `People` shows people and groups.
- The button at the right changes the order: `Newest first`, `Recently changed`, `Most connected` or `Random`. In a random order, `Shuffle` or ⌘R gives other things.
- `All of Are.na` next to it changes where Ashlar looks: everywhere, only in what you follow, or only in your own things.
- Type words in the field and press Enter to search. The best match is first then, and the ✕ in the field goes back to Explore. ⌥⌘F puts the cursor into this field, and `All of Are.na` at the right of the normal search takes its words with it.
- New words go to Are.na only when you press Enter, because Are.na limits requests. The words of the normal search never go there.
- Explore loads only what you look at, and makes no offline copy.
- A block opens as in a channel, and you can connect it with K. A click on a channel or a person opens it. Esc goes back.

### Search in images

On macOS, Ashlar can also look into the images. The options are in the settings, and they are off at the start:

- `Find images by description`: write what an image shows, such as `a red gate`. Use English. Below the blocks with these words come the images that look like it. If Ashlar is not sure about an image, `Show less certain results` shows it. It works only for the images that are on your Mac: the offline copy gets all of them.
- `Find similar images`: `More like this` on an image (or ⌘L) finds the images that look like it, the most similar ones first. You can add words and filters. Esc goes back one step.
- `Read the words in images`: the words of the search also find posters, book pages and screenshots.

The Vision framework of macOS looks once at each image that is on your Mac, and no image goes to the network. In a test, 60 images, most of them pages of text, needed 24 seconds. It works in the background with a low priority, and you can pause it in the settings. If you turn an option off, Ashlar deletes what it found.

For the descriptions, Ashlar downloads an AI model once (197 MB): [TIPSv2-B/14](https://huggingface.co/google/tipsv2-b14) of Google, with the [Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0). `model/make.py` changed it: its numbers have 8 bits, and it has the format of Core ML. On a Mac with an M1 Pro it needs 0.1 seconds for each image, and you can search during that time. In a test with 627 public images and 72 difficult descriptions, the correct image was the first result for 69 %, and one of the first ten for 94 %. The files are in [ashlar-model](https://github.com/statikowsky/ashlar-model).

## Data

Ashlar asks for the list of your channels, for the 50 blocks around the ones on the screen, and for their images. It shows the local data first, and then asks the server for changes. It keeps the images that you saw, up to 1 GB, and the original images too.

The files that you open are in `Opened`, for 30 days. On macOS they are read-only, so that you do not lose your changes: save a copy in another folder. A file from the offline copy opens from there.

The data is in `~/Library/Application Support/Ashlar`, or in `%LOCALAPPDATA%\Ashlar\Data` on Windows. `ASHLAR_CACHE` sets another folder.

### Offline copy

`Settings > Keep my channels on this computer` copies all blocks of your own channels, with their full JSON, and the images of the grid (800 px). It does not copy the channels of other people.

`Also copy original images and files` adds the originals: normal files, such as JPG and PDF, in `Originals/<channel>/` in the data folder. They come after the blocks. You can open and copy them without Ashlar.

- The bottom of the sidebar shows its progress, and an arrow marks the channel that it copies now. Without the sidebar, the header shows the progress.
- It sends at most 60 requests in a minute, and leaves 30 requests of the limit to the rest of the app.
- After the first time, it copies only the channels that changed. It checks the list each hour, and all pages of each channel once in 7 days.
- Its images do not count for the limit of 1 GB.
- A block that you remove from a channel keeps its original file. An image that changes on Are.na replaces its old file.
- The copy of the originals stops when the disk has less than 5 GB of free space.
- "Off" deletes nothing at once, but the images are then a normal cache. A sign-out deletes the copy, after a question. In `Originals`, it deletes only the files that Ashlar made.

The terms of Are.na restrict automated downloads, so do not make this faster or wider without their permission.

### Check of the local data

The settings show if all of the offline copy is here: the channels, the blocks, the images, the original files, and what the search in images knows about them. The check starts when you open the settings, or with `Check the Local Data` in the command palette. It reads only your disk.

`Repair` gets only what is missing. It does not touch a file that you changed. A block that Are.na could not make stays without an image: add it again.

### Limits of Are.na

Are.na limits the requests of each account. The settings show your plan, how many requests and changes are left, when all of them are there again, and the last error. These numbers come with the normal answers, so they need no request.

`Show the Requests to Are.na` in the palette opens a list of the last 200 requests, with the answer and the time of each one. The button with the picture adds the last 200 images and files. The list is only in memory. It never has your token, and a sign-out deletes it.

## Keys

| Key | Action |
| --- | --- |
| ⌘V | Add the clipboard to your open channel, or open the channel link in it |
| ⌘←, ⌘[ or Esc | Back |
| ⌘N | New channel |
| ⇧⌘N | New text in the open channel |
| ⌘B | Show or hide the sidebar |
| ⇧⌘P | Command palette: commands, your channels, and links |
| ⌘F | Search in your channels |
| ⇧⌘F | Filter the open channel |
| ⌘L | More images like the open block or the selected result (macOS) |
| ⌘C | Copy the image of the open block or of the selected result |
| K | Connect the block below the mouse, the selected result or the open block to a channel |
| E | Edit the block below the mouse, the selected result or the open block |
| ⌘⌫ (Windows: `Del`) | Remove the block below the mouse, the selected result or the open block from your channel |
| ⌥⌘F | Search in all of Are.na |
| X | Select the block below the mouse, or do not select it |
| ⌘A | Select all blocks |
| C | Open or close the comments of the open block |
| ⌘Z | Take back the last connection, removal, new block or move |
| ↓ or Enter | In the search field: go to the first block |
| ←, →, ↑, ↓ and Enter | In the results: select a block and open it |
| ⌘, | Settings |
| ⌘+ and ⌘- | Larger and smaller blocks |
| ⌘0 | Default block size |
| Pinch, or ⌘ and scroll | Change the block size smoothly |
| ⌘R | Refresh |
| ← and → | In a block: the previous and the next block |
| I | In a block: show or hide the information |
| Space | In a video or a sound file: play or pause |
| ⇧← and ⇧→ | In a video or a sound file: 5 seconds back and forward |
| M | In a block: sound off or on |
| ⌘+, ⌘- and ⌘0 | In a block: the size of the image |
| Space, ⇧Space, Home, End | Scroll the grid. Space also scrolls a long text |

On Windows, use Ctrl for ⌘. A click on a channel or a block opens it. ⌘ and a click on a block opens its page or its file directly.

## Hot reload

`./dev.sh` needs the `dx` tool in the same version as `subsecond` in `Cargo.lock` (0.7.10). Get it from the [Dioxus release](https://github.com/DioxusLabs/dioxus/releases/tag/v0.7.10) and put it in `.tools/`. It sends usage data; `.tools/dx config set disable-telemetry true` turns that off. A changed function body shows in the running app. A changed struct needs a restart.

## Check

```sh
./check.sh             # format, clippy, tests
./check.sh --measure   # also the start time and the frame times
```

The measurement uses an invisible window that does not take the focus.
