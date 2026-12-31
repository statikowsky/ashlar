# Ashlar: notes for AI agents

A native Are.na client: Rust, GPUI, macOS and Windows. The owner's priorities are speed of the app and speed of development.

## Structure
- `crates/ashlar-core`: API, SQLite cache, image pipeline, grid math. No UI code, so its tests run in one second. Put logic here when you can.
- `crates/ashlar-media`: the player for videos and sound files. It uses AVFoundation on macOS and Media Foundation on Windows, and has no UI code. On macOS, `web.rs` plays WebM files and the pages of YouTube and Vimeo in the web view of the system.
- `crates/ashlar-vision`: finds similar images and the words in images, with the Vision framework of macOS, and runs an AI model with Core ML. On Windows it does nothing.
- `model/make.py`: makes the files of the AI model from the model of Google. The app does not need it.
- `site`: the homepage. `site/README.md` explains its files.
- `crates/ashlar-app`: the GPUI interface. `browser.rs` is the main view, `browser/search.rs` is the search in it, `browser/connect.rs` connects blocks to channels, `picker.rs` is the panel for that, `browser/add.rs` adds new blocks, `adder.rs` is the panel for that, `browser/order.rs` moves blocks in their channel, `browser/revise.rs` makes, changes and deletes channels, and changes blocks, `form.rs` is the panel with the fields for that, `browser/care.rs` shows the check of the local data in the settings, `browser/news.rs` shows the feed and the notifications, `browser/talk.rs` is the part with the comments, `browser/explore.rs` is "Explore" and the search in all of Are.na, `browser/select.rs` changes many blocks in one step, `browser/export.rs` saves a file, copies a link and drags a file out of the window, `browser/activity.rs` is the panel with the last requests, `browser/menu.rs` has the menus, the copy of an image and the notes, `menus.rs` has the menus of the system and the keys for the window, `version.rs` says which build this is, `updates.rs` gets new versions with Sparkle, `tools.rs` has the buttons with an icon and the notes with their keys, `place.rs` puts the window at its last place, `viewer.rs` is one block in the full window, `viewer/also.rs` is the list of its other channels, and `player.rs` is its player.

## How data moves
1. Each frame, `Browser` tells the `Engine` which pages and images it wants, the most important ones first. The new list replaces the old one, so work that scrolled away stops.
2. The engine's threads read the cache, download, decode and scale. They send `Event`s.
3. Each frame, `Browser::take_events` puts the events into the state and draws them. Do not move this to a gpui task: gpui can delay a task for seconds during a scroll.

## Rules for speed
- No file, network or pixel work on the UI thread.
- A frame costs the same at 50 items and at 50,000 items: touch only the visible rows.
- Show the cached content first, then ask the server. The ETag makes an unchanged page cheap.
- For a change to drawing, scrolling or the start, run `./check.sh --measure` before and after, and report both.

## Rules for the memory
- Scale each image with `thumbs::scale`. A `Resizer` keeps a copy of the largest image that it ever had, and each thread has one: with photos that was 300 MB.
- Do not keep the file of an image in the memory. `moving.rs` reads a GIF from the disk while it plays.
- The decoded images of the grid have a limit (`MAX_BYTES` in `thumbs.rs` of the app). Each new place that keeps images needs one too.
- When the grid stays at one place for `LONG_REST`, `Browser::free_far_images` removes the images that are more than two screens away (`grid::near`). This must have all items of `load_order`, or the app loads the same images again at rest.
- macOS keeps free memory for the app. `Browser::rest_later` gives it back when no news comes for some seconds. Call it after an action that frees much.
- `footprint <pid>` shows the same number as the Activity Monitor, and `heap -s -H <pid>` shows the size of the pieces. For the owner of a piece, start a test copy with `MallocStackLogging=lite` and use `malloc_history <pid> -allBySize`.

## Rules for the token
- The token goes only to the API host, never to the image hosts, and never into a log, an error text or an argument of a process.
- `traffic.rs` in the core keeps what the answers say about the limits. It never gets the token or the body of a request, it is only in memory, and `Client::set_token` clears it. Do not send a request to get these numbers.
- `traffic.rs` also has the list of the last requests, for the panel in `browser/activity.rs`. The address of a file or an image goes there only through `place`, because the part after "?" can be a permission. Each new request in `api.rs` needs its `Sent` and its end.
- API requests wait until the app knows if there is a token (`Client::set_token`).
- All local data can be private: a sign-out deletes all of it. A write needs the `session` from before its request, so that a late answer does not come back after a sign-out.

## Rules for the offline copy
- `sync.rs` copies only the user's own channels, at `PACE`, with a free `RESERVE`. The terms of Are.na restrict automated downloads: do not add other channels or a higher speed.
- The database has the copy. To change its tables, add a line to `UPGRADES` in `store.rs`. Never change an old line, and never drop the data.
- A channel with a block in process (`Kind::Pending`) does not count as copied: its image and its file come later, and the date of the channel possibly does not change then. `Shared::watch` starts the copy again. After each pass, the copy tells the worker of `sight.rs` that there are new images (`Gaze::ring`).
- `checkup.rs` compares the local data with what the pages say. It sends no request, and the repair only removes marks in `copied`, so that the normal copy gets the rest at its normal speed. A user can change an original file: a file with another size counts as `changed`, and nothing replaces it. Some GIFs on Are.na have no correct end, so they are not damaged.
- `originals.rs` makes file names from text that other people can write. Every name goes through `clean`, no file replaces a file that Ashlar did not make, and each file gets the download mark of the system.
- On macOS the header is the title bar. Put each part that uses the mouse in `control`, or a drag on it moves the window.
- `zoom.rs` is only math: it gets the time and the space, and gives places. A grid at rest is a `uniform_list`; a grid in movement has its own places. Look at a picture in the middle of a movement after a change, because a test does not see an empty grid.
- A list from an expired token has only the public channels. Check the token (`list_again`) before each new list.

## Rules for changes on Are.na
- `connect.rs` in the core sends the changes. One thread sends them, one after the other, so an undo never comes before its connection. The UI gives each change a number and shows it at once; `Linked` and `Unlinked` are the answers.
- The API has no key against double requests. After a lost answer, and before a second try, ask the server first (`check`): a block must never be two times in a channel, and a channel must never exist two times. The tests in `engine.rs` prove this.
- The list of the user's channels comes from the search of Are.na. It can be some seconds late after a change, and the rows of a page have the opposite order of `sort`. Thus `last_changed_first` sorts it, `Links::correct` keeps a new channel, `late_channel` looks more than one time, and the list comes two times after a change.
- A connection that was there before (`WasThere`) is not ours: an undo must not remove it. Only `Removal`, which the user asks for by itself, removes such a connection. Its undo sends a `Link` with the same number, at the old position, and silent.
- `Made::was` in `browser/connect.rs` says that the item was in the channel before, thus the change is a removal. `turn` is the order of the user's actions: use it, and not the order of `made`.
- The grid shows a change before the server has it: `show_edits` gives the open `ChannelState` its `Edit`s. After the answer, `commit` makes the edit part of the data, and `Engine::renew` makes the answers from before the change old. Without that, a late page shows a removed block again.
- A removed block also goes out of the local pages in all orders (`Store::take_out`) and out of the search (`Shared::hide`).
- `add.rs` in the core makes new blocks. A file goes to the storage of Are.na first (`Client::upload`), on its own thread, so that the other changes do not wait. The token must not go to the storage. The name of a file goes there only through `plain_name`.
- An undo of an addition is a `Removal` with its number. The engine finds the real block (`Made::added`), or stops the upload (`Shared::uploads`). It cannot delete the block on Are.na: that is why a paste asks first.
- `Revisions::behind` keeps the panel with a new text while the user selects the channels for it: `leave_palette` shows it again, and `close_palette` deletes it.
- `browser::Quiet` says that the window is only for a test. Code that makes Ashlar the active app must look at it.
- A new block for many channels is one `Addition`: the server makes it in the first channel, and then the engine sends `Addition::then`, on the same thread. In the UI, the other channels have `Made::after` until the answer comes. When the first channel does not work, nothing goes to the others, and a second try sends all of them.
- After a lost answer, `find_added` looks for the new block at the top of the channel, without the blocks that were there before (`Made::known`).
- An item that the server does not have is a draft (`Item::draft`): it does not open, and nothing connects it. `Shared::watch` gets the first page again until no block is `Kind::Pending`.
- `shift.rs` in the core moves an item. The UI gives the items above the new place (`Where`), and not a number: the engine asks for the position of a neighbor directly before the move. Thus a second try does the same as the first one. `Made::moves` has the old and the new place, and an undo is a `Shift` with `back`.
- A move is not a connection: use `Links::connections` to count blocks or to find the channels of a block.
- `revise.rs` in the core changes the texts of an item, makes an empty channel and deletes a channel. These changes do not show before the answer: the panel (`Form`) waits, and keeps the text of the user after an error. Only changed fields go to the server, and a field stays closed until its newest text is here (`Engine::find_texts`), so that an old text never replaces a new one.
- Only the person who added a block can change it. `Item::author` says who that is, but an old local page does not have it: then the server says it (`Texts::is_own`).
- `Engine::finish_changes` lets the app wait a short time at its end, so that a change directly before ⌘Q is not lost. Count each new type of change in `open_changes`.
- `Store::revise` puts the new state of an item into all local pages, and `Store::forget_channel` removes a deleted channel. The original files stay: they belong to the user.
- Nobody can bring back a deleted channel. The user must type its name first. Do not add a faster way.
- `Revisions::correct` keeps new names and hides deleted channels, because the list of the server is late.
- Never send a change that the user did not make in this moment: no retry in the background, and no change from before a sign-out.
- A change of many blocks (`browser/select.rs`) has its own queue in the UI, `Batch`, with two changes on their way at the same time. The engine must not have all of them: "Stop", an undo and a sign-out take back the ones that did not go. `Made::is_many` says that a change belongs there.
- `Refusal::Limit` puts a change back into the queue, at its old place (`Job::turn`): the order of the changes is the order of the blocks in the channel. It is no failure, and the user sees the wait. Without a connection or a permission, the full queue fails, and only the user can send it again.
- The app asks one time before it quits with a full queue (`Browser::can_quit`), also for the close button of the window.
- An undo of many changes starts with the last one. Then each block finds the ones above it, in the grid and on the server.
- `Links` in `browser/connect.rs` has what the user sees (`there`) and what the server said (`on_server`). The number of blocks of a channel in the sidebar is the number of the server plus this difference.
- Writes have their own limit, separate from the reads (`Budget`).
- Never test a change with the real API or the owner's account. Use a local server with made-up data.

## Rules for the order
- `order.rs` in the core has the orders. The sidebar sorts its list itself. The palette and the panel for the channels always have the last changed channel first.
- Are.na sorts the blocks (`sort`), because only the visible pages are here. Each order has its own local pages with their own ETags: `BlockOrder::key` is their name in the table `pages`. Give a `BlockJob` the order of its grid, or its full data is not found.
- When all pages in the order of the channel are here, `Shared::arrange` makes the pages in the other orders from them. It must give the same order as the server: `created_at` in the API is the time of the connection (`connected_at`).
- `updated_at` in the API is the time when a connection changed, and not its block. Do not show it as "last changed".
- The filter button is the search with one channel selected (`FilterChannel`). It shows only for the user's own channels, because the search has no others.

## Rules for the other parts of Are.na
- These pages come only while the user looks at them: no list in the background, and no offline copy. The terms of Are.na forbid bulk downloads.
- `follow.rs` in the core has the channels that the user follows. The sidebar asks for a page when its rows are on the screen (`WantFollowed`), one time until a refresh. `Sidebar::channels` has only the user's own channels, because many parts use it to find out what the user can change.
- The API cannot follow or unfollow.
- `page.rs` in the core has the addresses of the pages that are not a channel, such as `@user/7`. An address is in the place of a slug: `Client::contents` and `Client::channel` ask for another path, and the grid, the local pages, the history and the block view work without other code. `Browser::shows_page` is true for them: they have no order, no filter and no owner. Such a page never opens at the start (`Shared::mark_opened`).
- `news.rs` in the core has the feed and the notifications. The server gives them in parts with a cursor, without page numbers and without a total. A `Tape` makes full pages of them, and it is only in memory. `Engine::open` goes on with the same tape, so "Back" sends no request; `Engine::renew_news` starts a new one. The total has always one page more, until the end is known: do not show it.
- The UI thread must not wait for a request: `Shared::news` holds the lock of the tapes only before and after it.
- An item of the news is the block, the channel or the person that a cell shows, and `Item::news` says what somebody did with it. The local page has the JSON of the item, and not of the activity, so that the block view finds it.
- `Kind::Person` has the address of its page in `Item::slug`. Use `Item::page` and `Item::is_block` to find out what a click does: a person can have the same number as a block.
- A notification becomes "read" only after a click of the user (`Browser::read_news`).
- "Explore" and the search in all of Are.na are one page (`Page::Search`, `browser/explore.rs`), with its own field `Browser::finder`. Without words it is "Explore" (`page::EXPLORE`). New words go to the server only after Enter. It is not a part of the local search, which sends no request. Without the Premium plan, the answer is 403 (`Error::NoPlan`, `Browser::offer_plan`).
- `Look` in `page.rs` has the type, the order and the place of the results, and all of it is in the address, such as `@search/Images,random=5,own/red`. Make an address only with `page::search`: the same results must have only one. A random order has a number, so that its pages fit together.
- The first `Engine::open` of results keeps only their first local page, because the others are from another day (`Shared::start_results`). "Back" shows all of them. The results in a random order go away at the next start.
- Are.na does not say how many connections a result has. Do not send a request for each block to find it.
- `comments.rs` in the core has the comments on a block, and `browser/talk.rs` shows them in the information of the block view. They are only in memory. The first page has the newest ones.
- After a lost answer, `Remark::known` has the comments from before the first try. The engine then reads the newest comments first, so that a comment is never there two times.
- While the user writes a comment (`Viewer::is_writing`), the root has the context `Page` and not `Block`: the letters are keys of the block view.
- The list of a person can have fewer channels than the number in the profile, because that number has the private ones too.

## Rules for the block view
- `browser.rs` says in each frame which block is open (`prepare_block`), and `viewer.rs` loads and draws it. The grid follows the open block, so its pages and small images load as usual.
- `look.rs` is only math: the place of the image, its size and its movement.
- The full data of a block comes from the saved JSON of its page. Do not send an API request for each block that the user passes.
- Other people write titles, texts, links and files. Open only addresses that pass `links::is_web`, and start only files that pass `Original::is_document`.
- The view covers the root, so the root gets no mouse events then.
- `also.rs` in the core has the channels that have a block (`Also`), and `viewer/also.rs` shows them. The first page comes when the user stays at a block. The next ones come only while the list is open: near the last visible row, or for an order that Are.na does not have. Such an order needs all channels, so it has a limit (`MAX_SORTED`): do not remove it.
- `Also::next` says which page is missing, and each page comes only one time. An answer that does not fit changes nothing.
- The list draws only the visible rows. The place of a scroll can be after the end for one frame: use `Viewer::scrolled`, and not the handle.
- A copy of an image is always a PNG with the color profile of the original: not all apps can paste other formats. The core makes it in the background, and it can need the network.

## Rules for files that go to other apps
- `export.rs` in the core puts the original file at the place that the user selected (`Engine::save_file`), or gives another app a file with its real name (`Engine::lend_file`). Both use `Shared::fetch_file`, which looks on this computer first.
- The files in `Opened` are read-only, and a copy of one is too. Thus another app gets a normal copy, in the folder with the end `.copy` next to it. `Opened::tidy` and a sign-out delete both.
- The system asks for the file of a drag only one time, when the mouse leaves the window, and it must be on the disk at that moment. `Browser::start_out` looks for it at the start of the drag. A download starts there only when a drag cannot be a move in the channel; in the user's own channels it starts near the edge of the window.
- While the panel of the system asks for a place (`Exports::panel`), the root has no actions. Without that, a key in the panel, such as ⌘⌫, would change a channel through the menu.
- Each file for another app gets the mark of a download, because other people can add files to an open channel.

## Rules for the search
- It searches only in the local pages of the user's own channels, and sends no request. Do not add one: the user types faster than the limit of the API.
- `search.rs` in the core keeps the texts of all blocks in memory. Before each search it reads only the pages with another `Version`, and a sign-out deletes it.
- The core also makes the list for the grid, so that the UI thread only shows it.
- With descriptions on, the list has up to three groups (`Groups`): the words, the images that show it, and the less certain ones. `Bands` in `grid.rs` is the space for their titles. A grid without groups is a `uniform_list`; with groups, `Browser::groups` places the visible rows.
- In the grid code, use `Browser::list`, not `channel`: it gives the results during a search. `Browser::above` is the space above the grid.
- `field.rs` is the only text field. Its keys have the context `Field`, and a field with more lines also has `Lines`. In a panel with fields (`Form`), ⌘Z changes the text, and not the last connection.
- `color.rs` finds the colors in the `blurhash` of an image, so it needs no image file. After a change to its rules, look at real images: a test with single colors is not sufficient.

## Rules for the search in images
- `sight.rs` in the core has the worker, the options and the progress. It knows no system: the app gives it `Eyes`. `ashlar-vision` has the Vision framework of macOS. Without `Eyes`, as on Windows, the UI shows nothing of this.
- The worker reads only images that are on the disk, and sends no request. It must save a result only while it has the lock of `Gaze` and the run is the same: then nothing comes back after "off" or a sign-out.
- Off deletes the results. Another `Eyes::version` deletes the prints, because the numbers do not fit together.
- An image that the system cannot read gets an empty result, or it would come again in each pass.
- `ALIKE` in `search.rs` is the limit for similar images. After a change, compare real photos: of the same subject, and of other ones.
- Only the block below the mouse gets the button `More like this` (`Browser::over`). A hidden one in each block can make the scroll slower.
- `More like this` asks the first time. A question is a normal window of the system, so `--like` works only when the option is on.

## Rules for the search with a description
- The model is TIPSv2-B/14 of Google (Apache License 2.0), changed by `model/make.py`. `describer.rs` in the app has its files, with the size and the SHA-256 of each one. A file with another SHA-256 never starts.
- `MODELS` in `main.rs` is the address of the files: a release of the public repository `statikowsky/ashlar-model`. Old versions of the app need their files, so do not change or delete a release: make a new one. Ask the owner before that. When it is empty, the UI shows nothing of this. In a debug build, `ASHLAR_MODELS` is the address of a local server.
- `describe.rs` in the core has the download, the split of a text into pieces and the size of the image. Only the thread `model` writes or deletes in the folder `model`. It is the only request of this feature, and it has no token.
- After a change to the split, run `ASHLAR_MODEL_TEST=<folder> cargo test -p ashlar-core`: the folder has `words.txt` and `tokens.json`, a list of texts with the numbers of the original code.
- The networks run on the main processor. The neural chip has the same speed, but its first start needs 35 seconds.
- The networks are in the memory only during the first pass, and while the search is open.
- `SHOWS`, `NEAR` and `COULD_SHOW` in `search.rs` are the limits. After a change, test long texts, single words, and texts that fit no image.
- Another `VERSION` in `describer.rs` deletes the old model and its results.

## Rules for moving images
- `moving.rs` decodes the GIFs of the grid and of an open block on worker threads, a few frames ahead. Do not keep all frames of a GIF in memory: a long one needs hundreds of megabytes.
- `Browser::play` gives the next frames to the grid or to the open block, and a timer draws the window again only when a frame is due. Do not draw at each frame of the screen for this.
- Images out of the screen, under a block or under the settings do not play, and nothing plays when the system asks for less movement.

## Rules for the player
- Nothing plays before the user starts it. When the user leaves the block, drop the player: then the sound stops at once.
- The player gets a file or a web address, and never the token.
- `Viewer::watch` looks at the player in each frame of the screen, but draws the window only for a new frame or a changed control. It stops when the player rests.
- On macOS a frame stays on the GPU (`gpui::surface`). GPUI cannot do this on Windows, so a frame is an image there.
- The web view is only for videos, not for other parts of the UI. It loads nothing before the first `play`, keeps no cookies, and a link in it opens in the browser.
- `film.rs` makes the address of a YouTube or Vimeo player. Put only a checked id into it: other people write the links.
- YouTube needs a `Referer`, and Vimeo needs the name of Safari in the user agent. Without them some videos do not start.
- The web view is an `NSView` below GPUI (`gpui::NativeView`). GPUI cannot do this on Windows. `--shot` does not show it, and it loads no video without a window.
- `browser::keep_keys` has the keys that work in a web view too. After the view closes, `Viewer::release_view` gives the focus back.
- `AVPlayer` works only on the main thread, and the UI tests do not run there. They have a made-up player, and `cargo test -p ashlar-media` tests the real one.

## Rules for keys
- The scroll keys have the context `Grid`, the keys of an open block have `Block`, the keys of the palette have `Palette`, the panel for the channels has `Palette` and `Picker`, a panel with fields has `Palette` and `Form`, and the keys between the results have `Results`. While the field of the search has the keys, the context is `Search`, and not `Grid`. A key without a modifier must have a context, or the palette cannot receive it as text. While a note offers `Undo`, the root has the context `Undo`: then ⌘Z also works in a field.
- The lines of the menu `Edit` are actions of `field.rs`. A field takes them first; in the grid, the browser does the same for blocks. Give a new line of this type to both.
- macOS adds lines to the menus with the names `Edit` and `Window`. Do not change these names.
- `tools::key_for` reads the name of a key from `shortcuts` in `main.rs`. Do not write a key into a text by hand.
- The icons are our own drawings in `tools.rs`. Do not copy the symbols of Apple: their license does not permit them on Windows.

## Rules for the updates
- Sparkle looks for a new version, asks the user, checks the signature and changes the app. `updates.rs` only starts it, and `bundle.sh` puts it into the app. Without its framework, as in a build of `cargo`, the UI shows nothing of this.
- The secret key is in the Keychain of the owner (`generate_keys --account ashlar`). Never show it, never put it into a file or on GitHub, and never make a new one: the apps out there accept only this key. Tests make their own key.
- Each release needs `appcast.xml` from `./release.sh`: Ashlar reads it from the newest release. Without it, no Ashlar finds a new version.
- The look sends nothing about the user, and not the version or the language (`setUserAgentString`, `setHttpHeaders`). It comes only after the user permits it. Do not turn on the system profile of Sparkle.
- Do not call Sparkle from an update of gpui when it can open a window or end the app: both need the state of gpui.
- A new version of Sparkle needs a new SHA-256 in `bundle.sh`, the new folder in `release.sh`, and a test with a server on this computer: a good update, a changed file, a list without a signature, and an older version. In a debug build in a bundle, `ASHLAR_UPDATES=1` starts the updates also with `--ghost`.

## Rules for tests
- Never test the offline copy with the real API: that downloads the channels of other people. Use a local server with made-up data.
- `crates/ashlar-core/tests/engine.rs` has a small local server in place of Are.na. `browser.rs` has the mouse and keyboard tests; they need `--features shots --target-dir target/shots`.
- The UI tests must not use the password store: it has the owner's real token.
- In a debug build, `ASHLAR_API` is the address of another server. A release build ignores it and uses the real Are.na.
- `--measure` and `--shot` always use the same window size, and not the saved place of the window. `--ghost` alone uses the saved place.
- Do not open a normal window in a test: it takes the owner's focus. Use `--ghost`, `--measure` or `--shot`.
- A picture of the UI: `cargo run --features shots --target-dir target/shots -- <slug> --shot out.png`.
- `--show check` opens the settings at the check of the local data, and `--show activity` opens the list of the requests. `--block 3` opens the third block, for a picture of the block view. `--search "text"` opens the search; it needs a token and local pages. `--block 3 --like` finds the images like the third block, and `--block 3 --show connect` opens the channels for it. `--play` also plays its file, without sound. `--click 168,24` and `--hover 224,24` use the mouse before the picture, for a menu or the note of a button. `--scroll 1140,600 300` turns the wheel at this place. `--menu 400,300` is a right click, and `--press cmd-z` is a key. The steps run in their order. `--paste text`, `--paste a.png` and `--drop a.png` add a block, `--hold a.png` holds a file over the grid. `--move 400,150 900,480` moves a block with the mouse, and `--carry` does the same without the end. All of these except `--hover`, `--scroll` and `--click` can change channels, so they need `ASHLAR_API`. Do not use the real clipboard in a test: the owner needs it.
- A guest can send 30 API requests in a minute. Do not send requests in a loop.

## Rules for the texts
- The public name is "Ashlar for Are.na": use it in full in titles and on the homepage, because other software has the name Ashlar too. In the app and in running text, "Ashlar" is sufficient.
- `README.md` is for people who want to use Ashlar: keep it short. `GUIDE.md` has all functions and keys: a change to one belongs there. `DEVELOPING.md` is for people who change the code.
- `README.md` says what goes to the network. A new address in the app must be in that table.

## Rules for the homepage
- The page says "No tracking", so it loads only its own files: no library, no font and no counter from another server. The rule in the head of `index.html` and `site/check.mjs` prove it.
- Each sentence on it must be true in the app. After a change to the app, look at the page: the size of the download, the options that are off at first, and what goes to the network.
- After a change in `site`, run `node site/check.mjs --shots <folder>` and look at the pictures. Ask the owner before you put it online (`gh workflow run pages.yml`).
- Nothing moves for a person who asks for less movement, and each film has a key to stop it.
- The app on the page and in the films has made-up channels. Do not use the owner's channels, and write the source of a new picture in `site/README.md`.

## Rules for commits
- Commit and push all finished work to `origin` when `./check.sh` passes. Do not ask before each push.
- The repository is public: everybody sees a push at once. Ask the owner before a force push, a new remote, a new release, or a change of a release. An old release stays as it is.
- Before a commit, read `git status`: no temporary code, no tokens and no private data.
- The Windows checks run on the owner's Windows PC, not on GitHub. The GitHub workflow starts only by hand: ask the owner before you start it.
- On the Mac, `cargo clippy -p ashlar-media --all-targets --target x86_64-pc-windows-msvc -- -D warnings` checks the Windows code of the player, but does not run it.
- Say it in the report if Windows did not check a change.
- `bundle.sh` gives the app its build number, which is the number of commits. `cargo` alone makes "a build for development".
- Share only a download from `./release.sh`, which uses `./bundle.sh zip`. It takes the paths of this computer out of the program, and stops when one is still there.

## Dependencies
- `gpui` and `gpui_platform` have an exact version, because GPUI is not at 1.0.
- Ashlar has the MIT license. `licenses.py` puts the licenses of the libraries into the app. When it stops at a new library, ask the owner: do not only add the name to `FREE`.
- The Rust version is in `rust-toolchain.toml`.
