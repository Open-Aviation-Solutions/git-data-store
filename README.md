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

`0.9.0` makes each refusal of
`GitStore::disconnect` a kind of `Error` of its own, so that an application words each
without the store's words: `SavesNotInHistory` and `Damaged` as before, and
`CommitNotHere`, `Disagreement`, `InDoubt`, `NotOnServersBranch`, `OtherRepository` and
`NoCopy`, where each was `Other`. `GitStore::may_disconnect` tells ahead, with nothing
changed, the error `disconnect` would answer, or none, by the same checks. A failure of the
system's over the copy (a full disk, a directory that can't be written) is `Error::Disk`
wherever it is met, not `Other`, which stays for what is none of the kinds. A disagreement
and a push in doubt are `Disagreement` and `InDoubt` wherever a call is refused for them.

`0.10.0` never replaces a damaged copy unless the caller says so: a refresh over one is
refused as `Error::Damaged`, with how much of it can still be read, and the copy is left as
it was.

### Moving from 0.9 to 0.10

- **Handle `Error::Damaged` from every refresh**: `refresh`, `refresh_if`,
  `refresh_if_replacing_started` and `replay_apart`. Until now they fetched a fresh copy over a
  damaged one. Now they are refused, each time, until you allow it. An application that does
  nothing else never mends a damaged copy.
- **To allow it**, ask the person, as what only that copy holds is lost but for the saves
  waiting (`waiting` says how many, or, as its `disagreement`, that it can't be told, as
  where the note of them is lost too: say so, and never that nothing waits), then call
  `refresh_replacing_damaged`, or `refresh_if_replacing_damaged` where you called
  `refresh_if`. Then `replay_apart`, as after any copy replaced: the saves waiting are to be
  tried. Allowed once is enough, whether a refresh or a replay met the damage. A replay can
  meet damage that `refresh` and `sync_state` don't tell, in what the saves waiting need, so
  handle its refusal too; and where your `Replay` answers `Failed` because a read of the files it
  was given was `Error::Damaged`, the way out of that `ReplayFailed` is the same.
- **`Error::Damaged(why)` is `Error::Damaged { readable, why }`.** `readable` is
  `Some` in those refusals and in `disconnect`'s and `may_disconnect`'s, with a `Readable`:
  `All` of the files, `Part` of them, or `Nothing`. It is `None` from any other call.
- **`sync_state` answers `damaged`** for copies it called `synced` or `waiting`, or failed on:
  one a save found damaged, one that lost its branch and the server's ref, and one whose
  configuration doesn't say whose it is. With saves waiting it can be `disagreement` instead;
  `may_disconnect` answers `Damaged` either way, with nothing fetched. Damage in a file or the
  history is told only by the refresh that comes upon it.
- **`waiting` answers a disagreement**, and no error, over a copy that can't be read or
  doesn't say whose it is, with a save noted or none.
- What 0.9 stored is read as it is, with nothing to migrate, and a copy that is sound is
  refreshed as before.

## Reporting a problem, and contributing

Report a problem, or propose a change, in this repository's
[issues](https://github.com/Open-Aviation-Solutions/git-data-store/issues).

## Development

Requires a Rust toolchain, a C linker (`build-essential` on Debian/Ubuntu),
`git`, `curl` and `tar`. The first `make check` downloads
[addlicense](https://github.com/google/addlicense)'s release binary into
`.bin/`, and checks it against the checksum pinned in the `Makefile`.

```sh
make help            # list targets
make build           # build the crate
make test            # run the tests
make check           # clippy, format check, licence headers, tests
```

## Licence

[Mozilla Public License 2.0](LICENSE). Each source file carries the licence's
notice.
