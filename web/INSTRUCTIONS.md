# The page's package

`@open-aviation-solutions/git-data-store-ui`: the page's side of the store, written once for
every application that takes the crate. Why, what goes in it and in what order is
[ADR 0002](../ADRs/0002-the-pages-side-written-once.md): read it first. So far it holds what the
sync icon shows, worked out and worded. Nothing is drawn yet (git-data-store#98).

- **`src/host.ts`**: what the package asks of the application it is in (`SyncHost`), and the
  crate's spelling of what comes back. **`src/failures.ts`**: why a sync came to nothing, in
  words. **`src/icon.ts`**: `syncIcon`, from the facts to what
  the icon and its popover show.
- **Every state, wording and decision is a Node test**, over the made-up host where a host is
  needed (`tests/made-up-host.ts`). Decide nothing in code that a Node test can't import.
- **The words name no application, and nothing of what its records are**: what they are called
  is the host's (`Called`), as are the words of its own failures. Nor do they say send, fetch,
  commit, git or repository. `tests/words.test.ts` reads what is answered in every combination
  of the facts for both, and holds the icon to what is true of each.
- **A failure is worded by its kind, never by its `why`**, which is for logs. Why the changes and
  the copy disagree has no kind, so the crate's reasons are worded here, one by one
  (`disagreementWords`); one not known here is not shown.
- **A damaged copy is replaced only after a warning** (the owner's, on #94): `SyncIcon.replaces`
  is what to ask before Refresh does anything. The crate's `refresh`, `refresh_if` and `replay_apart` replace
  one unasked, so wherever the state, the host or the last sync says that it is damaged, or it
  can't be read, no other button is offered. `tests/from-the-crate.json` has what the crate does
  over each damage, and `tests/host.test.ts` holds the icon to it. Damage that only a fetch comes
  upon can't be known here: the host is to keep it from being replaced (`SyncHost.sync`).
- **What isn't known is null, and never none**: the icon says what is known all the same, and
  offers no button that might replace a damaged copy unasked.
- **The crate's spelling is not typed here by hand.** `tests/from-the-crate.json` is written by
  the crate's own test (`crates/git-data-store/src/page_tests.rs`, `make web-spelling`), which
  fails where it is out of date; `tests/spelling.test.ts` holds the types and the words to it. The
  kinds that signing in answers are typed there, as the crate has no words for them yet.
- **At most 8 browser tests in all**, in `browser-tests/`, held by `tests/browser-tests.test.ts`.
  The number is the owner's, and is never raised to fit. One for each piece, of one path; a few
  more only for what a browser alone shows (focus, the keyboard, a phone's size, large text),
  tagged to run at a release only: `test("…", { tag: "@release" }, …)`. There are none yet, and
  no target runs them: the first comes with its own.

## Commands

`make web-check`, part of `make check`, installs what is needed (Node 24), then checks the types,
builds `dist/` and runs the tests. In `web/`, once it is built, `npm test` runs the tests alone.

## Publishing

**Its version** shares the crate's major and minor number, and has its own patch: a test holds
the two together, so a minor release of the crate raises `version` here too (`npm version
<version> --no-git-tag-version`, in `web/`). A change to anything that one reads of the other is
a minor release of both.

**Nothing is published yet, and no merge publishes it.** The workflow
(`.github/workflows/publish-ui.yml`) runs only when started by hand on `main`, and `"private":
true` in `package.json` makes npm refuse even then. One job builds and checks the package, with
no token to publish with; another publishes what that one built, and runs no other code. The first publication is the owner's, as
npm takes a trusted publisher only for a package that exists:

1. Take out `"private": true`, in a pull request.
2. From `main`, once `make check` has passed, which builds what is published:
   `npm publish --access public` in `web/`, signed in to
   npm as a member of the organisation who may publish; then tag that commit
   `git-data-store-ui-v<version>`.
3. On npm, the package's Settings, Trusted Publisher: GitHub Actions, organisation
   `Open-Aviation-Solutions`, repository `git-data-store`, workflow `publish-ui.yml`,
   environment `release`.

After that, each version is published by starting the workflow on `main`, which tags it. **A minor
release of the crate is not finished until that is done**, or npm has no package for that crate.
