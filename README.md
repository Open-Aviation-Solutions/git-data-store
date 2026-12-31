# git-data-store

A Rust library for keeping an application's data in a git repository: a bare
copy of the repository in a directory on the device, read and changed offline,
with each save committed and kept waiting until it is fetched and pushed over
HTTPS. Its saves are changesets: the files to write, the files to delete, and
the directories that may be left empty.

It is written first for the
[Open Aviation Solutions](https://github.com/Open-Aviation-Solutions) tools:
[pilot-logbook](https://github.com/Open-Aviation-Solutions/pilot-logbook),
where it began, and
[pilot-training](https://github.com/Open-Aviation-Solutions/pilot-training).
The extraction is decided on
[pilot-logbook#440](https://github.com/Open-Aviation-Solutions/pilot-logbook/issues/440),
and the store's place in pilot-training in its
[ADR 0001](https://github.com/Open-Aviation-Solutions/pilot-training/blob/main/ADRs/0001-architecture-and-shared-crates.md#2-the-git-store).

## The crate

**`git-data-store`** is the store (`GitStore`), moved here from
pilot-logbook's `rust/git`. It keeps each save as a commit in the copy, with
what the application says the save did beside it, until it is sent; mends a
copy that is damaged, or that an app killed part-way through a write; and
speaks git's smart HTTP itself, through gitoxide's smaller crates and
`reqwest`, starting no program. A save is handed to it as what it writes and
deletes (`StoredFile`, `Changeset`), and files are named by patterns
(`pattern_matches`, `pattern_prefix`, `pattern_covers`). How it works, and
what holds, is in
[its `INSTRUCTIONS.md`](crates/git-data-store/INSTRUCTIONS.md).

With the optional feature `sign-in`, which is off by default and brings no
dependency, the crate also signs a person in to the server that holds the
repository, by the device flow (`sign_in::SignIn`), and asks GitHub what the
sign-in reaches: the account, and the repositories its GitHub App is installed
on (`sign_in::github`).

## The page's package

`web/` is `@open-aviation-solutions/git-data-store-ui`, on npm from 0.15.0 on: what a person is shown
of the store, written once for every application that uses the crate
([ADR 0002](ADRs/0002-the-pages-side-written-once.md)). So far it holds the sync icon and its
popover. [Its README](web/README.md) says how it is used.

## Versions

Until `1.0` a breaking release is a minor version, so take it by a caret
range, as
[`INSTRUCTIONS.md`, "Consumers"](INSTRUCTIONS.md#consumers) sets out.

## Status

`0.1.0` is the store as pilot-logbook had it, moved here without anything of
the logbook's. `0.1.1` is the same code: its `git-data-store` takes
`git-data-store-changeset` by exactly that version. `0.2.0` adds a copy started
on the device with no repository (settings with no address, and
`GitStore::start`), whose commits are its history until a repository is
connected. `0.3.0` adds the replay of saves made offline (`GitStore::replay`):
each is run again through the application's own use case, over the server's
newest files, and sent. `0.4.0` folds `git-data-store-changeset`, which held
the changeset and the patterns apart for code compiled to wasm, back into
`git-data-store`, and retires it. `0.5.0` replays each save as a three-way
comparison of what it was read at, what it asked and what is there now
([ADR 0001](ADRs/0001-saves-read-at-a-commit.md)): saves are built again apart and the
branch moved once (`replay_apart`), a save arrives and a question is answered through the
same use case (`put`, `in_place_of`, `drop_in_question`), and 0.3.0's `GitStore::replay`,
`sent_already` and the public `keep` go. `0.7.0` connects a copy started on the device to a
repository (`GitStore::connect`): its whole history is sent to an empty one, and a repository
with a history of its own is refused (`Error::HasOtherHistory`), with nothing sent; and
disconnects a repository's copy (`GitStore::disconnect`), keeping its records and history as
a copy started on the device, with nothing fetched or sent. A host asks what the copy here is
(`GitStore::copy_here`: none, a repository's, one started on the device, or damaged), and not
`holds_repository` with `exists`, to know what to open on. `0.8.0` lets a person who started
on the device use a repository's copy instead
(`GitStore::refresh_if_replacing_started`): the copy started here is replaced only once the
repository's is fetched and accepted, and kept as it was if not. It also answers the one sync
state a host shows (`GitStore::sync_state`): what the copy here is and what waits, put
together, with the counts and times beside it; `copy_here` and `waiting` give the detail.

In `0.9.0`, which is breaking, each refusal of
`GitStore::disconnect` is a kind of `Error` of its own, so that an application words each
without the store's words: `SavesNotInHistory` and `Damaged` as before, and
`CommitNotHere`, `Disagreement`, `InDoubt`, `NotOnServersBranch`, `OtherRepository` and
`NoCopy`, where each was `Other`. `GitStore::may_disconnect` tells ahead, with nothing
changed, the error `disconnect` would answer, or none, by the same checks. A failure of the
system's over the copy (a full disk, a directory that can't be written) is `Error::Disk`
wherever it is met, not `Other`, which stays for what is none of the kinds. A disagreement
and a push in doubt are `Disagreement` and `InDoubt` wherever a call is refused for them.

`0.10.0` adds the optional feature `sign-in`, and changes nothing without it.

In `0.11.0`, which is breaking, an answer to a save in question stands: a save that was
waiting when it was given, and would change what it wrote, is asked about, where it could
replace the answer unasked.

In `0.12.0`, which is breaking, a later correction of a record that the save answered had made
is carried out again, in each field that the answer left alone, where `0.11.0` asked about it.
An answer's `read_at` is the commit whose record the answer was made over: the rule is in
`in_place_of`'s documentation. Older values said to be read at a newer commit replace what is
there, a later correction of the person's own included, with nobody asked.

In `0.13.0`, which is breaking, each repository a sign-in finds says whether everybody can read
it (`sign_in::github::Repository`'s new field `visibility`): `Private`, `Internal`, `Public` or
`NotSaid`. One that keeps something from the public goes on only with `Private`.

In `0.14.0`, which is breaking, a save in question is asked about before it replaces what the
person saved since with the ordinary form, but in a few known cases; and one that keeps what an
answer changed in a list is no longer always asked about. An answer that holds an older value can
still replace a later correction unasked. `SyncState` gains the field `asks`, how many saves need
the person's answer, and `Error::kind` says a failure's kind as a word. The
[0.14.0 entry](INSTRUCTIONS.md#releases) has all of it.

In `0.15.0` a damaged copy that a call replaces is kept beside the new one, and no longer
removed. It takes the place of one kept before it. After any call that may fetch, whatever it
answered, `GitStore::take_replaced` says whether it replaced one, for the application to tell the
person. `forget_copy` removes the one kept. An application should leave `kept-damaged` and
`replaced-damaged`, beside the copy, out of its backups. And `GitStore::start_again_as_warned`
starts again only where what waits is still what the person was warned of. The
[0.15.0 entry](INSTRUCTIONS.md#releases) has all of it.

## Reporting a problem, and contributing

Report a problem, or propose a change, in this repository's
[issues](https://github.com/Open-Aviation-Solutions/git-data-store/issues).

## Development

Requires a Rust toolchain, a C linker (`build-essential` on Debian/Ubuntu),
`git`, `curl` and `tar`, and Node 24 and `jq` for the page's package. The first `make check` downloads
[addlicense](https://github.com/google/addlicense)'s release binary into
`.bin/`, and checks it against the checksum pinned in the `Makefile`. It also downloads a Chromium of
Playwright's, where there is none, for the page's package's browser test, which needs the system's
libraries for it.

```sh
make help            # list targets
make build           # build the crate
make test            # run the tests
make check           # clippy, format check, licence headers, tests, the page's package and its browser test
```

## Licence

[Mozilla Public License 2.0](LICENSE). Each source file carries the licence's
notice.
