# To do

Ideas for Ashlar, the most useful ones first. Nothing here is decided: ask the owner before you start one. Remove an item when it is done.

## 1. Select many blocks

Now one block can go to many channels, but not many blocks at the same time.

- Select blocks in the grid and in the results of the search.
- Connect, remove or move all of them in one step, and take that step back with one ⌘Z.
- Each block is its own request: `POST /v3/connections` takes one block and up to 20 channels. The Free plan permits 30 changes in a minute and 300 in an hour, so a large selection needs time. Show the progress, and what did not work.

## 2. A real installation

- Ashlar opens from `target/`, the build folder. `cargo clean` deletes it. Put the app into the Applications folder.

## 3. More of Are.na

Ashlar shows the user's own channels, and other channels only from a link. This is what the API permits (version 3.0.0, read on 2026-12-30 from `https://api.are.na/v3/openapi`):

| Feature | API | Condition |
| --- | --- | --- |
| Channels, people and groups that the user follows | `GET /v3/users/{id}/following` | |
| Follow or unfollow | Not in the API | Only on the website |
| Feed | `GET /v3/me/feed` | Sign-in |
| Notifications, and "mark as read" | `/v3/me/notifications` | Sign-in |
| Profiles, followers, channels and blocks of a person | `/v3/users/{id}` | |
| Comments: read, write, and delete the user's own | `/v3/blocks/{id}/comments`, `/v3/comments/{id}` | Sign-in to write or delete |
| Search in all of Are.na | `GET /v3/search` | Premium plan or higher |
| Groups | `/v3/groups` | Sign-in for changes |

A good order:

1. The followed channels in the sidebar: the grid can already show them.
2. The feed.
3. Profiles: a click on a name shows the channels of that person.
4. Comments, in the information of a block.
5. The search in all of Are.na, only for a plan that has it. It must be separate from the local search, which sends no request.

Load these pages only while the user looks at them. The API forbids bulk downloads, so the offline copy stays only for the user's own channels.

## 4. Only to share the app

- A signature and a notarization from Apple. Without them, another Mac shows a warning.
- Automatic updates.
- Tests on Windows: nobody tested the newest changes there.

## Later, if it is necessary

- **The memory of the word reader.** After Ashlar reads the words in new images, macOS keeps its recognition data in the app: about 95 MB in a test, until the app ends. A small helper program that quits after the work gives it back, and a crash there does not stop Ashlar. But it is more code, and the data loads again each time. Wait until the memory is a problem.
- **The memory of the grid.** It keeps up to 256 MB of decoded images (`MAX_BYTES` in `thumbs.rs` of the app). A smaller limit needs less memory, but a scroll back must decode more images again.
- **Many channels for dropped files and new texts.** `More channels…` works for a paste. Dropped files and ⇧⌘N add only to the open channel, and K connects the blocks after that.
