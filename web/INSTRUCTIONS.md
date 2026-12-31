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
  a question. An application may take it only with the crate at 0.15.0 or later (git-data-store#59), and once its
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

`make web-check`, part of `make check`, installs what is needed, then checks the types,
builds `dist/` and runs the tests. It needs Node 24, and `jq` for the test of the release's steps. In `web/`, once it is built, `npm test` runs the tests alone.

`make web-browser-test`, part of `make check` too, runs the browser tests but those for a release,
in a Chromium that it downloads where there is none, over a page served at a port that is free. It
runs `make web-check` first, as each builds `dist/` afresh. **Before the package is published, and after
Ionic is updated, run `make web-browser-test-all`**, which runs every one.

## Publishing

**Its version** shares the crate's major and minor number, and has its own patch: a test holds
the two together, so a minor release of the crate raises `version` here too (`npm version
<version> --no-git-tag-version`, in `web/`). A change to anything that one reads of the other is
a minor release of both.

**The crate's release publishes it** (`.github/workflows/release.yml`, its `ui-` jobs): each push to
`main` whose `version` here is not on npm yet, with the crate's minor release or for a patch of this
package alone. So raising `version` in a pull request is all that a release of it takes. The crate goes
first, with its tag, and waits for nothing of the package's. The package is not published where
`tests/from-the-crate.json` isn't just what it is at the tag of the crate's version. One job builds and checks the package, with no token to publish
with; another, in the environment `npm`, publishes what that one built, and runs no other code; a third
tags the commit `git-data-store-ui-v<version>`, where that is the commit that npm has the version from. **A minor
release of the crate is not finished until all are green**, or npm has no package for that crate. What to do
where one failed is in the [root instructions](../INSTRUCTIONS.md#releasing).

### The first version

0.15.0 goes out with the crate's 0.15.0, by the workflow. npm takes a trusted publisher only in the settings
of a package that exists, so a placeholder with nothing in it, 0.0.0, is published by hand first. Done once, by
a person who may publish for the npm organisation, one thing at a time, in this order. Steps 1 to 3 can be done
at any time before the merge. **Steps 4 to 6 are to be within 2 days:** npm lets a trusted publisher that has
published nothing in that time expire
([its documentation](https://docs.npmjs.com/trusted-publishers#trusted-publisher-configuration-expiry), read on
31 December 2026).

1. **Check who may publish the crate** (done, 31 December 2026): on crates.io, `git-data-store`'s Settings, Trusted
   Publishing. Right is one publisher, with workflow `release.yml` and environment `release`. With no environment
   named there, the package's job could publish the crate.
2. **Make the environment on GitHub** (done, 31 December 2026): the repository's Settings, Environments, `npm`, with
   "Deployment branches" at "Selected branches and tags", and the branch `main` alone. Without that rule a workflow on
   any branch could publish.
3. **Publish the placeholder.** In a terminal, as a whole:

   ```sh
   cd "$(mktemp -d)"
   cat > package.json <<'END'
   {
     "name": "@open-aviation-solutions/git-data-store-ui",
     "version": "0.0.0",
     "description": "A placeholder with nothing in it. Use 0.15.0 or later.",
     "license": "MPL-2.0",
     "repository": {
       "type": "git",
       "url": "git+https://github.com/Open-Aviation-Solutions/git-data-store.git",
       "directory": "web"
     }
   }
   END
   npm pack --dry-run
   ```

   It lists `package.json` and nothing else. Then, there too:

   ```sh
   npm login
   npm publish --access public
   ```

   npm asks for your second factor, and ends with `+ @open-aviation-solutions/git-data-store-ui@0.0.0`. If it says
   403 or 404, that account may not publish for the organisation: an owner of it on npm can allow it. If anything
   else, or nothing, look with `npm view @open-aviation-solutions/git-data-store-ui version` before trying again, as a
   version can be published only once.
4. **Add the trusted publisher on npm:** the package's page, Settings, Trusted Publisher, GitHub Actions.
   Organisation `Open-Aviation-Solutions`, repository `git-data-store`, workflow `release.yml`, environment `npm`,
   each spelt just so, capitals too, as npm checks none of them. **Under "Allowed actions", allow `npm publish`:** without
   that it may only stage a version, for a person to approve.
5. **Shut the other way in:** the package's Settings, Publishing access, "Require two-factor authentication and
   disallow tokens", then Update Package Settings. The workflow uses no token of that kind, and goes on working.
6. **Merge the release**, within 2 days of step 4. The Release run publishes the crate and tags it, then
   the package: `ui-publish` and `ui-tag` go green, and `npm view
   @open-aviation-solutions/git-data-store-ui version` says `0.15.0`.
7. **Say on npm what the placeholder is**, if you like: `npm deprecate
   @open-aviation-solutions/git-data-store-ui@0.0.0 "A placeholder with nothing in it. Use 0.15.0 or later."`

**If a job of the package's fails once the crate is out**, nothing is lost: the crate is published and stays so, and only
the package is missing. Don't re-run all the jobs, only the failed ones. By the job:

- **`ui-publish` is refused:** the lines with `oidc` in its log say why. A trusted publisher can't be changed: where
  a field of step 4 is wrong, or the 2 days are over, delete it and add it again. Then re-run the failed jobs, within
  2 days of that.
- **`ui-version` only warns that the package is not on npm**, and the run is green: step 3 was not done. Do steps 3 to 5,
  then re-run the `ui-version` job by the icon beside its name, which runs those that wait for it too.
- **`ui-build` fails each time:** mend it in a pull request that leaves both versions and
  `web/tests/from-the-crate.json` as they are. Its merge publishes the package at 0.15.0. Merge no change to that file
  before then. If the 2 days run out meanwhile, delete the trusted publisher and add it again just before that merge.

**Once 0.15.0 is on npm**, in one pull request: take these steps out, but for what 2, 4 and 5 set up; and in
`ui-version` in `release.yml`, where npm has no such package, have an error in place of the warning, with
`exit 1`. Its case in `tests/package.test.ts` then expects `false`.
