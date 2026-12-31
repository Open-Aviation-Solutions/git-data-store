# The page's package

`@open-aviation-solutions/git-data-store-ui`: the page's side of the store, written once for
every application that takes the crate. Why, what goes in it and in what order is
[ADR 0002](../ADRs/0002-the-pages-side-written-once.md): read it first. So far it holds the sync
icon and its popover (git-data-store#98). [README.md](README.md) is what an application's author
reads: what they answer and tell it, call by call. Keep it with `src/host.ts`.

- **`src/host.ts`**: what the package asks of the application it is in (`SyncHost`), and the
  crate's spelling of what comes back. **`src/failures.ts`**: why a sync came to nothing, in
  words. **`src/icon.ts`**: `syncIcon`, from the facts to what
  the icon and its popover show. **`src/learnt.ts`**: what the page has learnt of the records it shows, each
  thing with what it was learnt of. **`src/watch.ts`**: when the host is asked, and what the button
  does. **`src/said.ts`**: what a screen reader is told, and when Start again is taken
  away. **`src/sync-icons.ts`**: the elements, and nothing decided but where the focus goes.
- **Ionic is the application's** (a peer dependency, as the ADR has it): nothing of it is imported,
  so that Node can load the package, and its elements are used by name. From 9.1 a popover's dialog
  is an element inside it, and before that the popover itself: `SyncIcons.dialog` is which.
- **The package syncs nothing by itself**, and replaces no copy known to be damaged without a press and
  a question. An application may take it only once git-data-store#59 is in a release of the crate, and its
  own syncs leave a copy known to be damaged and answer `damaged` (README).
- **Every state, wording and decision is a Node test**, over the made-up host where a host is
  needed (`tests/made-up-host.ts`). Decide nothing in code that a Node test can't import. That host syncs
  by the README's steps and nothing else, and `tests/steps.test.ts` takes it through each state that the
  crate wrote: change the steps and the host together.
- **The words name no application, and nothing of what its records are**: what they are called
  is the host's (`Called`), as are the words of its own failures. Nor do they say send, fetch,
  commit, git or repository. `tests/words.test.ts` reads what is answered in every combination
  of the facts for both, and holds the icon to what is true of each.
- **A failure is worded by its kind, never by its `why`**, which is for logs. Why the changes and
  the copy disagree has no kind, so the crate's reasons are worded here, one by one
  (`disagreementWords`); one not known here is not shown. Two of them also decide the button: that the
  copy can't be read (Refresh), and that the server's branch is lost (Sync now, as the crate refuses to
  start again until a sync has found it: #114).
- **A copy known to be damaged is replaced only after a warning** (the owner's, on #94 and #98):
  `SyncIcon.replaces` is what to ask before Refresh does anything. The crate's `refresh`,
  `refresh_if` and `replay_apart` replace one unasked, so wherever the state, the host or a sync
  says that it is damaged, or it can't be read, no other button is offered.
  `tests/from-the-crate.json` has what the crate does over each damage, and `tests/host.test.ts`
  holds the icon to it. GitHub may have nothing to take in its place, and the crate then keeps it:
  the words never promise a new one.
- **Where only a fetch comes upon the damage**, the crate replaces the copy in that same fetch, and keeps
  the damaged one (#59). The person is told afterwards, whoever asked for the sync (`Sent.replaced`,
  `SyncIcon.tells`). Nothing here gets anything out of the one kept, so no words promise it.
- **Agreeing is for the records that were asked about, and for that once** (`SyncWatch.pressed`), and the
  host replaces no copy that is whole by then. A copy has no name here: another damaged one that has
  come in its place meanwhile would be replaced, and kept.
- **What is learnt has an end** (`src/learnt.ts`, whose first lines are the rules): what it is of, and
  the one or two things that show it to be over. Until then it stays. Where a rule would need the
  time of something, ask the host for the plain fact (`Sent.fetched`). Add nothing learnt outside that
  file, and none without a rule there, an entry in the README's table, and a line in
  `tests/learnt.test.ts`, which holds the icon to a second statement of the rules over every short
  run of what can come (about 5 seconds).
- **What isn't known is null, and never none**: the icon says what is known all the same, and
  offers no button that might replace a damaged copy unasked.
- **The crate's spelling is not typed here by hand.** `tests/from-the-crate.json` is written by
  the crate's own test (`crates/git-data-store/src/page_tests.rs`, `make web-spelling`), which
  fails where it is out of date; `tests/spelling.test.ts` holds the types and the words to it. The
  kinds that signing in answers are typed there, as the crate has no words for them yet.
- **At most 8 browser tests in all**, in `browser-tests/`, held by `tests/browser-tests.test.ts`.
  The number is the owner's, and is never raised to fit. One for each piece, of one path; a few
  more only for what a browser alone shows (focus, the keyboard, a phone's size, large text),
  tagged to run at a release only: `test("…", { tag: "@release" }, …)`. They run over
  `browser-tests/page/`, an application as small as can be, which takes the built package by its
  name with Vite. Before a key is pressed or a place measured, wait for what is opening or closing
  to have done so (`still`).

## Commands

`make web-check`, part of `make check`, installs what is needed (Node 24), then checks the types,
builds `dist/` and runs the tests. In `web/`, once it is built, `npm test` runs the tests alone.

`make web-browser-test`, part of `make check` too, runs the browser tests but those for a release,
in a Chromium that it downloads where there is none, over a page served at a port that is free. It
runs `make web-check` first, as each builds `dist/` afresh. **Before the package is published, and after
Ionic is updated, run `make web-browser-test-all`**, which runs every one.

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
