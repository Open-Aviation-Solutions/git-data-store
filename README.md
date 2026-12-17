# git-data-store

Rust libraries for keeping an application's data in a git repository: a bare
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

## The crates

- **`git-data-store`**: the store (`GitStore`), moved here from
  pilot-logbook's `rust/git`. It keeps each save as a commit in the copy, with
  what the application says the save did beside it, until it is sent; mends a
  copy that is damaged, or that an app killed part-way through a write; and
  speaks git's smart HTTP itself, through gitoxide's smaller crates and
  `reqwest`, starting no program. How it works, and what holds, is in
  [its `INSTRUCTIONS.md`](crates/git-data-store/INSTRUCTIONS.md).
- **`git-data-store-changeset`**: what a save writes and deletes
  (`StoredFile`, `Changeset`) and the patterns that name stored files
  (`pattern_matches`, `pattern_prefix`, `pattern_covers`), with no git and no
  network, for code that decides what a save changes without storing it, such
  as code compiled to wasm.

The two are released together, at one version. Until `1.0` a breaking release
is a minor version, so take them by a caret range, as
[`INSTRUCTIONS.md`, "Consumers"](INSTRUCTIONS.md#consumers) sets out.

## Status

`0.1.0` is the store as pilot-logbook had it, moved here without anything of
the logbook's. `0.1.1` is the same code: its `git-data-store` takes
`git-data-store-changeset` by exactly that version. `0.2.0` adds a copy started
on the device with no repository (settings with no address, and
`GitStore::start`), whose commits are its history until a repository is
connected. `0.3.0` adds the replay of saves made offline (`GitStore::replay`):
each is run again through the application's own use case, over the server's
newest files, and sent.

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
make build           # build both crates
make test            # run the tests
make check           # clippy, format check, licence headers, tests
```

## Licence

[Mozilla Public License 2.0](LICENSE). Each source file carries the licence's
notice.
