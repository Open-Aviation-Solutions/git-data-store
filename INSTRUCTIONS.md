# git-data-store — Working Instructions

An application's data kept in a git repository, in Rust: a bare copy in a
directory, read and changed offline, with saves kept waiting until they are
sent. It is extracted from
[pilot-logbook](https://github.com/Open-Aviation-Solutions/pilot-logbook)'s
`rust/git` so that pilot-logbook and
[pilot-training](https://github.com/Open-Aviation-Solutions/pilot-training)
share it. The extraction, and the decisions it rests on, are on
[pilot-logbook#440](https://github.com/Open-Aviation-Solutions/pilot-logbook/issues/440)
(its "Needs input (2026-12-17)" proposal and the answers to it); read them
before changing what the crates hold.

## Purpose and scope

The store keeps any application's files. Nothing in it is one application's:
not its records, its layout, its rules, or its wording. What a save changes
is decided by the application and handed to the store as a changeset; what a
save meant (its intent, kept beside the copy until it is sent, so that it can
be replayed) is opaque text to the store, versioned by each application.

Out of scope (do not add here): an application's stored format or layout, its
rules, and any user interface.

## The two crates

Released together, at the workspace's one version (`Cargo.toml`'s
`[workspace.package]`), and the store takes the changeset crate by exactly that
version (`=0.3.0`), so that a version of the store settles both:

- **`git-data-store`** (`crates/git-data-store`): the store. Its
  `rust-version` is what gitoxide needs. How it works, what holds, and what to
  watch for in a release of gitoxide are in its own
  [`INSTRUCTIONS.md`](crates/git-data-store/INSTRUCTIONS.md): read it before
  changing the store.
- **`git-data-store-changeset`** (`crates/git-data-store-changeset`): the
  files types (`StoredFile`, `Changeset`) and the patterns (`pattern_matches`,
  `pattern_prefix`, `pattern_covers`). It is for code that decides what a save
  changes but must not take git or the network: pilot-logbook's
  `pilot-logbook-json`, which is compiled to wasm for its page. So it depends
  on nothing of git or the network, and keeps that crate's `rust-version`
  (1.86).

The small crate is for the interim only. Once pilot-logbook's rules no longer
run in the page
([pilot-logbook#459](https://github.com/Open-Aviation-Solutions/pilot-logbook/issues/459)),
`pilot-logbook-json` can take `git-data-store` itself, and the small crate is
folded back into it and retired.

Matching a path and covering a pattern read `**` the same way, through one
function (`segments_match`), so that the two cannot come to differ: a pattern
said to cover another whose files it does not all match would lose files.
Keep it that way.

## Conventions

- **Discuss before implementing** non-trivial design changes, on an issue.
- **The MPL notice heads each file** in `src/`, `tests/`, the `Makefile`,
  each `Cargo.toml` and the workflows (the licence's Exhibit A, in that
  file's comment syntax); `addlicense -l mpl <file>` adds it.
  `make license-check`, part of `make check`, runs `addlicense -check` over the
  tracked files, which fails on a Rust, TOML or YAML file with no licence
  header, though it does not check that the header is the MPL's wording. It
  does not check the `Makefile`, which it does not recognise.
- **Each crate's `LICENSE` is a link** to the repository's, so that each
  crate's package holds the licence.

## Consumers

`pilot-logbook` (its `pilot-logbook-json` takes `git-data-store-changeset`,
its local server and pilot-logbook-tauri take `git-data-store`) and
`pilot-training`.

Choose the best API, not the compatible one: while the crates are on `0.x`, a
breaking change is fine, landed with a matching pull request in each
consumer.

While on `0.x`, a breaking release bumps the minor version (`0.3.0`), and a
compatible one the patch. Breaking includes a change to the API and any change
that could alter what a consumer stores or reads: the copy's layout on the
device, the file of waiting saves, and the commits a save makes. Consumers
take the crates by a caret range (`^0.3.0`), not pinned exactly, so that a
build with several of them has one copy of each; a cargo update then takes up
patches but not a breaking release, which each consumer moves to in a pull
request of its own. The exception is pilot-logbook-tauri, an app that nothing
else depends on: it takes `git-data-store` by an exact version, the one its
page's release was tested with, so that cargo has one choice for each crate
(decided on pilot-logbook#440).

### Releases

- **0.1.0**: the store as pilot-logbook had it, moved here (pilot-logbook#440).
- **0.1.1**: the same code, with the store taking the changeset crate by exactly its
  own version (pilot-logbook#440).
- **0.2.0**: a copy started on the device with no repository (git-data-store#3):
  `Settings::repo_url` is an `Option`, `GitStore::start`, and `Error::NoRepository`.
- **0.3.0**: the replay driver, `GitStore::replay` with the `Replay` trait, for saves
  waiting to be run again through an application's use cases (git-data-store#6, designed on
  pilot-logbook#440). Nothing that was there changed.

## Releasing

Bump `version` in the workspace's `Cargo.toml` in a pull request, with
`git-data-store`'s dependency on `git-data-store-changeset` (the `=` version
beside the path, in `crates/git-data-store/Cargo.toml`) raised to match, and
`Cargo.lock` with them. With the `=` left behind cargo cannot resolve the
workspace, so `make check` fails. Merging it is the release, of both crates.

On each push to `main`, the Release
workflow (`.github/workflows/release.yml`) asks crates.io which of the crates
it does not hold at that version yet. When any is missing, it runs
`make check`, publishes those missing through trusted publishing (no crates.io
token is kept in the repository), `git-data-store-changeset` first, and tags
the commit `v<version>`. Don't push version tags by hand: nothing runs on them.
A run that failed part-way is finished by re-running its failed jobs: the
publishing job asks crates.io again before each crate and skips one already
there, and the tagging job leaves a tag that already names the commit.

Only `main` can release. The publishing job runs in the `release` environment,
which GitHub allows only on `main`, and crates.io's trusted publisher accepts
only that environment; `main` changes only through a pull request with CI
passing.

### Setting it up

crates.io offers trusted publishing only for a crate that already exists, so
the first release is a person's, in this order:

1. **Publish the first version of each crate by hand**: from `main`, once the
   store's code is here, so that the first version is the real `0.1.0` and
   not a placeholder: `cargo publish -p git-data-store-changeset`, then
   `cargo publish -p git-data-store`. Then tag the published commit on `main`
   by hand, since the workflow tags only a version it publishes itself:
   `git tag v0.1.0 <commit> && git push origin v0.1.0` (a lightweight tag, as
   the workflow makes).
2. **Set up GitHub**: create the `release` environment with a deployment rule
   allowing only the branch `main`, and protect `main`: a pull request, the
   `check` status required, admins included.
3. **Register the trusted publisher on crates.io, for each crate**: the
   crate's Settings → Trusted Publishing, owner `Open-Aviation-Solutions`,
   repository `git-data-store`, workflow `release.yml`, environment `release`.

Until steps 1 and 3 are done, the Release run goes red on each push to `main`:
it sees the version missing from crates.io and tries, and the
trusted-publishing exchange fails, so nothing is published. Until step 2 is
done, GitHub creates the `release` environment with no rule on it.

## Commands

`make help` lists the targets; `make check` (lint with `cargo clippy
--workspace --all-targets -- -D warnings`, format check, licence headers,
tests) is what CI and the Release workflow run. CI runs on a pull request
that is not a draft.
