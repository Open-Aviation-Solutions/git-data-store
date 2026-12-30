# Architecture decision records

A decision that shapes more than one change (what the store keeps, what its interface
promises, what is left to each application) is recorded here, once, with why it was made.
Issues say what to build and track the work; an ADR says what was decided and what follows
from it, so a later change can see what it would be undoing.

- **One file per decision**, numbered in order: `NNNN-short-name.md`. A number is never
  reused.
- **Status**: *Proposed* (open for the owner to decide, or decided and not yet built),
  *Accepted*, or *Superseded by NNNN*. While the crate is on `0.x`, an accepted ADR may be
  amended in place: its status line says when and why, dated, and each changed paragraph
  notes what it said before. From 1.0 on, an accepted ADR is not rewritten to say something else: a new
  one supersedes it, and the old one says so in its status line.
- **Sections**: Context (what forced the decision, with its sources), the options weighed,
  Decision, Consequences (what it costs, and what has to change), and what is still open
  or not solved.
- **Issue numbers.** A bare `#N` is this repository's; another's is named in full
  (`pilot-logbook#440`).

| ADR | Decision | Status |
|---|---|---|
| [0001](0001-saves-read-at-a-commit.md) | A save records the commit it was read at, and is replayed through the application's use case as a three-way comparison whose base git keeps; the store replays apart and moves the branch once | Accepted |
| [0002](0002-the-pages-side-written-once.md) | The page's side of the store (the sync icon, the reminder, signing in and connecting, a question's panel) is written once, as an npm package beside the crate, which asks its host through a small interface | Proposed |
