# 0002: The page's side of the store is written once, as a package beside the crate

**Status:** Proposed, 30 December 2026. Built so far: the package
(#97), and in it the sync icon and its popover (#98). Each point marked "decided by the
owner" is from #94: its "Answers (2026-12-30)", "Answer (2026-12-30): the package's name",
"Requirement (2026-12-30): few browser tests, limited from the start" and "Answers
(2026-12-30): versions, and a damaged copy". Each marked "proposed" is still to be agreed.

## Context

The store is shared: this crate holds the copy on the device, the saves waiting, fetching
and sending, the sign-in, and the driver that replays a save (ADR 0001). Each application
gives it its own rules for a save that no longer fits, in Rust, and tests them there.

What a person sees of that is not shared. pilot-logbook and pilot-training each have their
own sync icon and popover, reminder of changes not synced, sign-in, connecting, and panel for
a save in question. The two were one once and have been mended apart: pilot-training's
`web/src/sync-icon.ts` says so in its first lines, and differs from pilot-logbook's in 378
lines. checklist has none yet, and would write a third (checklist#34).

Each copy is tested in a browser. On 29 December 2026 pilot-logbook had about 313 browser
tests of sync, offline, clashes, sign-in, the store and connecting, and pilot-training 186
(pilot-logbook#692). They check much the same behaviour, and they are most of what a pull
request in either waits for.

A read of the applications' Rust, asked for by #94's point 8, found that the page is not
all that is written more than once: the order in which the store's calls are made around a
save, and what is told of the saves waiting, are written in each application too (the
comparison of 30 December 2026, on #94). That is recorded here only as a consequence: what
moves into the crate is decided issue by issue.

## The options weighed

**Where the page's side lives.**

- *In each application, as now.* What it costs is above.
- *In `open-aviation-components`.* That holds the briefings' diagrams, has no tie to this
  crate, and would be released apart from the states it draws.
- *In a repository of its own.* A change to a state the crate answers would then be two
  pull requests and two releases that must agree.
- *Here, beside the crate.* The icon's states are this crate's `SyncState`; one change
  moves both, and one release carries both. **Chosen.**

**How an application takes it.** A git dependency at a tag, a file copied in by a script,
GitHub's package registry (private, and a token for every install), or the public npm
registry, as the crate is taken from crates.io. **The last, chosen.**

**Signing in from the page or from Rust.** pilot-logbook signs in from the page and gives
its token with each call; pilot-training signs in through Rust, on this crate's `sign-in`
feature, and its page never sees a token. The package can assume only one. **Rust's,
chosen**, as the page then holds no token.

**Ionic.** Plain elements that each page styles, or Ionic taken as given. All three pages
use it, and the icon, its popover and the reminder's toast are Ionic's already. **Taken as
given.**

## Decision

1. **The page's side of the store is a package in this repository**, under `web/`, released
   with the crate. *Decided by the owner.*
2. **It is `@open-aviation-solutions/git-data-store-ui`, on the public npm registry**, taken
   by a version range. `-ui`, as Ionic is required now and may not always be; the bare name
   is left for the store itself. The npm organisation exists already, and publishes
   `@open-aviation-solutions/components`. *Decided by the owner.*
3. **What is in it, in this order:** the sync icon, its popover and its words; the reminder
   of changes not synced; signing in, connecting and choosing a repository; the frame of a
   question's panel, which the application fills with its own record. Marks on the rows
   whose save waits stay with each application's lists. *Decided by the owner.*
4. **Signing in is Rust's**, on this crate's `sign-in` feature. pilot-logbook moves to it.
   *Decided by the owner.*
5. **The package asks its host for what it needs through a small interface, written down
   here**, and has a made-up host for its own tests, so that they need no application.
   *Decided by the owner; the interface below is proposed.*
6. **Ionic is a peer dependency.** *Decided by the owner.*
7. **It starts from pilot-training's copy**, which was written after the crate was taken
   out and is the smaller. pilot-logbook's cases are brought to it as tests. *Decided by the
   owner.*
8. **Few browser tests, limited from the first piece.** *Decided by the owner:*
   - each state, wording and decision is a Node test against the made-up host, and nothing
     is decided in code that a Node test can't import;
   - one browser test for each piece, of one path;
   - a few more only for what a browser alone shows (focus and the keyboard in the popover
     and the panel, a phone's size and large text), tagged to run at a release only, as
     pilot-logbook#693 sets up;
   - 8 browser tests in all, held to by a test that counts them. The number is the owner's
     to raise, and is never raised to fit;
   - each application keeps one test showing that the package is wired in, and removes its
     own of sync, sign-in and connecting as it moves to the package.
9. **What stays an application's own:** its rules for a save (`impl Replay`), the words and
   fields of its own records in a question's panel, and what its records are called.
   *Decided by the owner, as the issue's aim.*

### The host's interface (proposed)

At the level this record needs: what the package asks, and of whom. The names and the exact
spelling are settled in the pull request of the piece that first uses each part.

**What the application's API answers, as this crate spells it.** The package reads these
and never works a state out again.

| Asked | Answers | For |
|---|---|---|
| the sync state | this crate's `SyncState`, unchanged, with how many saves need an answer | the icon |
| what waits | the saves' ids and the commit the records are at | the warning before Start again |
| whether the records changed elsewhere | yes or no, with nothing fetched | the icon |
| sync, which leaves a copy known to be damaged as it is | the saves in question, and why the rest were not sent, by a kind | the icon, the reminder |
| replace a damaged copy, as the person has just agreed to | the same as sync; only a sync where it is no longer damaged | the icon |
| start again, given what was warned of | the same; refused where that is no longer what is there | the icon |
| the sign-in: start, the next step, who is signed in, the repositories it reaches, sign out | as pilot-training's API answers them today | signing in |
| connect, finish a connect, may take, take, disconnect, may disconnect, whether the repository holds what is here, sign out and remove | the same | connecting |
| the saves in question; drop one | each with the store's `Question` and the save it depends on | a question's panel |

A failure is told by a kind, a word of this crate's, which the package words. An
application may add kinds of its own, with their words.

**What the application's page gives.**

- *One thing at a time:* a way to make a call once no save or sync is under way, and
  whether the page is busy with a save.
- *Where its links go:* to Profile, and to the changes that need an answer.
- *What its records are called,* and who is spoken to: "your logbook", "your records",
  "your checklists". The package's words take these and hold no application's name.
- *Why a sync is not offered,* in the application's own sentence, where it has a reason of
  its own (pilot-logbook's update, say).
- *Somewhere to keep the reminder's last mark,* and whether an overlay is open, which the
  reminder waits for.
- *What fills a question's panel:* for each save in question, what it asked, in the
  application's words and fields, and the form that answers it. The package draws the
  frame: the heading, what it depends on, Drop, and where the focus goes.

**What the package never does:** hold a token, read or write a record, decide whether a
save fits, or call a server itself.

### Versions (decided by the owner)

The package and the crate share their major and minor number, and each has its own patch.

- A change to anything that one half reads of the other (a state, a question, a failure's
  kind) is a minor release of both, together.
- A fix to one half alone (a word, a focus, a bug in the crate that changes no spelling) is
  a patch of that half alone.
- An application checks, in a test of its own, that the two it has agree in major and
  minor.

Weighed against one number for both: a word fixed in the popover would then publish the
crate again unchanged, and a fix in the crate would publish the package again.

## Consequences

- **This repository gains a page package**, with Node tests, at most 8 browser tests, and a
  second thing to publish at a release. Its checks grow by those. The first publication to
  npm is the owner's to make.
- **The crate's interface changes first, in small ways**, so that the package can read it
  without each application's help: a failure's kind as a word; how many saves need an
  answer, apart from those to be tried; and Start again given what the person was warned
  of. Each is an issue of its own, for the owner to approve, as three applications take the
  crate. The comparison on #94 lists these and the rest.
- **pilot-training changes least and moves first**, piece by piece, as its copy is the
  start: each move is its own issue there, and removes its copy and its browser tests of
  that piece.
- **pilot-logbook changes most.** Its pilots sign in again once it signs in through Rust,
  and its page stops holding a token. That move is in pilot-logbook, before the package's
  third piece, and is tried on a phone by the owner before it is released.
- **checklist writes no copy.** checklist#34 uses the icon from the package, or waits for
  it.
- **Where the applications behave differently, one way is chosen as each piece is built**,
  and the other application changes: section D of the comparison. The first is decided by
  the owner: a copy found damaged is replaced only after a warning, as pilot-logbook does
  (pilot-logbook#557). pilot-training, which refreshes by itself, changes to that. Where only
  the fetch itself comes upon the damage, the copy is replaced in it and kept (#59), and the
  person is told afterwards (the owner's, on #98, 31 December 2026).
- **The culls under way don't wait** (pilot-logbook#694 and #696, pilot-training#234,
  checklist#78). What they keep of sync, sign-in and connecting is written so that it can
  be removed once the package has that piece.

## Still open

1. **The interface's names and spelling**: settled piece by piece.
2. **What moves from the applications' Rust into the crate**, and in what order: the
   comparison's sections A and B, each for the owner to approve as an issue. Whether the
   store keeps a save's question is a change to what is stored, and is asked apart.
