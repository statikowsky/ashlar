# To do

Ideas for Ashlar, the most useful ones first. Ask the owner before you start one: only the first two are decided. Remove an item when it is done.

## 1. The first version with updates

Ashlar can get new versions now, but `v0.1.0` cannot: its users must download the next version by hand. So publish it soon (`DEVELOPING.md`, "A new release"). Ask the owner first.

- **A copy of the secret key.** It is only in the Keychain of the owner. Without it, nobody can send an update.
- **A test on the newest macOS.** The updates had their tests on macOS 15 only.

## 2. After the first release

Version 0.1.0 is public since 2026-12-31, with the homepage.

- **One test of the full way** from the public homepage, on a Mac that never had Ashlar. The steps after the first dialog had no test with Ashlar itself.
- **The owner's Homebrew tap,** as a second way to install it. It is not tested.

## 3. More of Are.na

Ashlar has the channels of other people, the feed, the notifications, the comments and the search. This is what is not there (version 3.0.0, read on 2026-12-30 from `https://api.are.na/v3/openapi`):

| Feature | API | Condition |
| --- | --- | --- |
| People and groups that the user follows | `GET /v3/users/{id}/following` | |
| Follow or unfollow | Not in the API | Only on the website |
| Followers and blocks of a person | `/v3/users/{id}` | |
| Groups | `/v3/groups` | Sign-in for changes |

Load these pages only while the user looks at them. The API forbids bulk downloads, so the offline copy stays only for the user's own channels.

## 4. More of macOS

- **A Share menu** for a block: AirDrop, Messages, Mail.
- **Save to Ashlar from other apps**, through their Share menu. It probably needs the signature from Apple first.
- **VoiceOver**, for people who cannot see the screen.

## 5. Only to share the app

- A signature and a notarization from Apple. Without them, another Mac shows a warning.
- Tests on Windows: nobody tested the newest changes there.

## Later, if it is necessary

- **`By name` for the channels in `Following`.** The last followed one is first now. Are.na sorts this list only by date, so another order needs all its pages first.
- **The memory of the word reader.** After Ashlar reads the words in new images, macOS keeps its recognition data in the app: about 95 MB in a test, until the app ends. A small helper program that quits after the work gives it back, and a crash there does not stop Ashlar. But it is more code, and the data loads again each time. Wait until the memory is a problem.
- **The memory of the grid.** While the user moves, it keeps up to 256 MB of decoded images (`MAX_BYTES` in `thumbs.rs` of the app). After 30 seconds at one place, only the near ones stay. A smaller limit needs less memory, but a scroll back must decode more images again.
