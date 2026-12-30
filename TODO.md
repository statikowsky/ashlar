# To do

Ideas for Ashlar, the most useful ones first. Nothing here is decided: ask the owner before you start one. Remove an item when it is done.

## 1. More of Are.na

Ashlar has the channels of other people, the feed, the notifications, the comments and the search. This is what is not there (version 3.0.0, read on 2026-12-30 from `https://api.are.na/v3/openapi`):

| Feature | API | Condition |
| --- | --- | --- |
| People and groups that the user follows | `GET /v3/users/{id}/following` | |
| Follow or unfollow | Not in the API | Only on the website |
| Followers and blocks of a person | `/v3/users/{id}` | |
| Groups | `/v3/groups` | Sign-in for changes |

Load these pages only while the user looks at them. The API forbids bulk downloads, so the offline copy stays only for the user's own channels.

## 2. More of macOS

- **A Share menu** for a block: AirDrop, Messages, Mail.
- **Save to Ashlar from other apps**, through their Share menu. It probably needs the signature from Apple first.
- **VoiceOver**, for people who cannot see the screen.

## 3. Only to share the app

- A signature and a notarization from Apple. Without them, another Mac shows a warning.
- A check for updates, and then automatic updates. The repository is private, so the app needs a public place that knows the newest version. The settings and `About Ashlar` show only the version that runs.
- Tests on Windows: nobody tested the newest changes there.

## Later, if it is necessary

- **`By name` for the channels in `Following`.** The last followed one is first now. Are.na sorts this list only by date, so another order needs all its pages first.
- **The memory of the word reader.** After Ashlar reads the words in new images, macOS keeps its recognition data in the app: about 95 MB in a test, until the app ends. A small helper program that quits after the work gives it back, and a crash there does not stop Ashlar. But it is more code, and the data loads again each time. Wait until the memory is a problem.
- **The memory of the grid.** While the user moves, it keeps up to 256 MB of decoded images (`MAX_BYTES` in `thumbs.rs` of the app). After 30 seconds at one place, only the near ones stay. A smaller limit needs less memory, but a scroll back must decode more images again.
