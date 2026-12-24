# 0001: A save is read at a commit, and replayed as a three-way comparison

**Status:** Accepted on 19 December 2026, built in #11 to #15 and released as 0.5.0. The direction and each point marked "decided by the owner" are the
owner's [answers of 18 December 2026](https://github.com/Open-Aviation-Solutions/pilot-training/issues/29#issuecomment-7850434525)
on pilot-training#29, to [the proposal](https://github.com/Open-Aviation-Solutions/pilot-training/issues/29#issuecomment-7838755444)
there, whose design this records. The points marked "decided by the owner on #10" are the
owner's [answers of 18 December 2026](https://github.com/Open-Aviation-Solutions/git-data-store/issues/10#issuecomment-7852567038)
on #10, to the questions its review raised. Those marked "decided by the owner on #12" or
"on #13" are the owner's answers of 18 December 2026 on those issues, and the changes from
them, and from #21, were made as it was accepted (#15). Amended on 19 December 2026 by #27
(released as 0.5.1), from its answers of that day (the last, "Answers (2026-12-19, second)",
deciding which rule): a save that comes to nothing is not dropped while any save before it is
in question, as a deletion of a record a save in question makes was lost so. The paragraphs it
changed say what they said before. Amended on 19 December 2026 by #26 (for 0.6.0), from its
"Answers (2026-12-19)", "Answers (2026-12-19), the review's four points", "Answers
(2026-12-19), the second review" and "Answers (2026-12-19), the third review": a replay the
application could not make (`Replayed::Failed`) stops the call, and nothing more changes; a
drop tries no save, and answers the saves still to be tried; and `drop_in_question` is
renamed `drop_save`. The
paragraphs it added say so, and the one it changed ("A save in question keeps back only what
depends on it") says what it said before. Amended on 19 December 2026 by #29 (for 0.6.0), from
its "Answers (2026-12-19)" and "Answers (2026-12-19), the second review of part 2 (#34)":
each save has an id of the store's own, with the commits that have carried it noted; a save
that came to nothing is held only behind a save in question it was read over; one that comes
to nothing as it arrives, read over one, is kept to be tried (`Saved::Held`); and the saves
stay in the order they were tried. The drop's removal of saves that came to nothing was tried
and taken out, so #26's known item stands. The paragraphs it changed say what they said
before. Amended on 19 December 2026 by #31 (for 0.6.0), from its "Answers (2026-12-19)": a
push known not to have been taken leaves no doubt, judged by how far it got. The paragraph it
added, under step 4 of section 3, says so. Amended on 22 December 2026 by #69, from its
"Answers (2026-12-22)" and "Answers (2026-12-22, second question)": an answer in another's
place stands over the saves waiting when it was given. The paragraph it added, in section 3 ("Saved again is the person's last word"), says so. Amended on 23 December 2026 by #82,
from the architect's answers of that day on #80, given in the owner's absence, which the
owner confirms before 0.12.0 is published: which commit an answer is read at. The paragraph it
changed, in section 3, says what it said before. Amended on 24 December 2026 by #89, from
the owner's answers of 23 and 24 December 2026 on #89: an older value never replaces a newer one
through a save in question unless the person was asked about it. The paragraph it
added is in section 3 ("An older value is asked about before it replaces a newer one"). Amended on
24 December 2026 by #80, from the owner's answers of that day on #80 and #89: an answer is asked
about once more where it would replace what the person was not shown. The paragraph it added
follows that one ("An answer replaces only what the person was shown").

Note: pilot-training#29's answers were given on 18 December 2026; that comment is headed
"Answers (2026-12-19)" and is cited by that name.

**Issues:** pilot-training#29 (the decision, and its parts: #10 to #15 here). It replaces
the replay driver of 0.3.0 (#6), designed on
[pilot-logbook#440](https://github.com/Open-Aviation-Solutions/pilot-logbook/issues/440)
("The replay loop for several writers"), whose shape it keeps.

**Names.** Decided by the owner (answer 6), where they differ from 0.4.0's: a save that no
longer fits is **in question** (not `held`); a question is **answered** (`answer`, not
`decide`); a save that can't be tried until an earlier one is answered **depends on** it
(`depends_on`, not `behind`); the commit a save was made over is its **`read_at`** (not
`made_over`); what a save asked is its **intent** throughout (not `act`). `Replay` is
kept. Unchanged: `waiting`, `send`, `in_doubt`, `disagreement`, `MovedOn`, `drop`,
`in_place_of`, `cautions`, and `was`, `asked` and `now` for the three sides of the
comparison. `keep` becomes internal to the driver; `start_again` stays, as the way out of
a disagreement alone. `answer` (with `drop` and `in_place_of`) is the application's word,
and the concept's; the store's calls are `put`, `in_place_of` and `drop_in_question`
(decided by the owner on #13), as a call named `drop` would read as Rust's destructor.
`drop_in_question` is renamed `drop_save` (#26, its third review's answers), as it drops a
save to be tried too.

## Context

The store keeps a bare copy of an application's repository on the device. Each save is a
commit with its intent kept beside the copy in `waiting.json`, sent forward only, with no
merge commits. When the server's branch has moved, 0.3.0's `GitStore::replay` refreshes,
`start_again`s (every save loses its commit, to be planned again), has the application run
each save's use case again over the files as they then are, keeps each, and sends them in
one push. The first save that no longer fits is held, and every save after it.

That is the right shape: Replicache arrives at the same one (see "Prior work"). What each
application grew around it, one use case at a time, is not.

**pilot-logbook** (`rust/api`, merged 2026-12-18 through pilot-logbook#473 to pilot-logbook#476) finds
out whether what a save was made over has changed in two ways:

- **`was`**: the pilot and aircraft corrections (`correct_pilot`, `correct_aircraft`) carry
  the record as read, through the page, the call and the rule, which refuses with
  `Rule::ChangedSince` where the stored one differs.
- **`made_over`**: entry corrections and deletions carry a version, a hash over a fixed
  list of 33 fields (`ENTRY_FIELDS`, `version_of`, `entry_version` in `rust/api/src/save.rs`),
  with a version of its own for the list. A save over another version is refused on
  arrival as `changed_before`, and held on replay.

**pilot-training** recorded on 2026-12-17 (pilot-training#14, pilot-training#15 and pilot-training#25) that a correction carries
`was`, as pilot-logbook's pilot corrections do. Nothing in it corrects a record yet.

What that cost, each from the code or the reviews:

1. **Change detection is written per use case, twice over.** `was` is plumbed through every
   layer for each rule; `made_over` needs a field list, a version for it and a hash. A field
   left out is not checked, and each new kind of record would need one or the other again.
2. **State kept beside the saves goes out of step.** Four reviews of pilot-logbook#475 each
   found new bugs in the marks of saves held behind a change, until the owner decided to work
   the mark out from the save itself. The same holds for what is still kept in the API's
   memory: why each save is held (`Hold`), and what each round of a decision came to
   (`Instead`). A decision is checked against the version in memory, not the one the page
   showed (pilot-logbook#475, "Known and left").
3. **A waiting save has two forms.** After `start_again` each is "to be planned again", with
   no commit. So every read plans the waiting saves over the files (`shown.rs`), a replay
   stopped part-way shows less than before it started, and a decision needs the server,
   because the driver starts with a refresh.
4. **"Already there" is a table of use cases** matched against the rules' error fields
   (`already_there`).
5. **Everything after the first held save waits**, whether or not it has anything to do
   with it.
6. **Arrival and replay answer differently**: `changed_since` as a field error of the rules,
   `changed_before` as an error of the call, a hold in `waiting`.

Most of pilot-logbook's `rust/api/src/waiting.rs` (863 lines) and `shown.rs` (176) is this
bookkeeping, not logbooks. The cases it has to cover are pilot-logbook#427 (a waiting save
that no longer fits) and pilot-logbook#435 (a correction waiting behind a changed log undid the
pilot's change: 1 landing logged, corrected to 2, the log changed to 4, the logbook showed
2).

## Options

### A. `was` in every request

Each correcting use case takes the record as read and refuses where the stored one differs.

- For: no field list; the check is in the rules, tested there; the rules see what was read.
- Against: still written once per use case, with the page sending the record back each
  time. All or nothing unless each rule writes its own merge. A deletion, and a view across
  several files, each need their own form of it. `was` is spelled as the app read it when the
  save was made, so an app update between the save and its replay compares an old reading
  with a new one. It does nothing for costs 2 to 6.

### B. A version hash for every record

`made_over`, generalised.

- For: small; works for a view across files.
- Against: a field list and its version per kind of record, with a field left out unchecked.
  It can say only "changed", never what, so nothing can be merged and the person can't be
  shown the difference. The check sits outside the rules.

### C. Merge the files with git, then check the result

Saves are commits and nothing else; coming back online is a rebase with a three-way merge of
the stored files, and the application validates the merged state, as Dolt does.

- For: the least machinery, and no intent kept at all.
- Against: the owner's reason on pilot-logbook#440 stands. Rules here are transitions, not
  only constraints on a state: cautions a person confirms, records derived from others,
  paths made from names. A changeset planned over old files and merged as text carries stale
  derived parts. A whole-state check would be written for each application, and can't say
  which save to ask about. A file-level merge works on stored spellings, so a migration on
  one side and a correction on the other clash for no reason a person would recognise.

### D. A different store underneath: an operation log, or a CRDT

- Against: it gives up plain files (git-bug) or the rules (CRDTs). Not explored further.

### E. Replay through the rules, as a three-way whose base git keeps (chosen)

It keeps A's virtues (no field list, the rules see what was read, fields can be merged), B's
(one small token, views across files) and the one useful thing in C (git already holds the
base), and it is where the bookkeeping of costs 2 to 6 can go.

**The git implementation stays gitoxide** (decided by the owner, answer 9). Jujutsu's library
fetches and pushes by running `git`, which a phone does not have, and its conflicts are
merges of files, which this design does not use.

## Decision

Decided by the owner (answer 1): a save records the commit it was read at, is replayed as a
three-way comparison, and the driver builds apart and moves the branch once.

### 1. A save is an intent, read at a commit

A save is what it is now: the application's call, with the ids it made once, kept as its
intent beside the copy until it is sent, and a commit on the branch. One field is added,
kept by the store with the save:

- **`read_at`: the id of the commit the person was shown** when they made it.

Every read the application answers says which commit it was read at, and the page sends it
back with the save. A save that names none (a new record, a call from a script) is read at
the commit the branch is at when it arrives.

This rests on something the store already does and will say out loud: **nothing is ever
removed from the copy's object storage.** `start_again` moves a ref, `packing.rs` packs every
loose object, reachable or not, and there is no garbage collection. So a commit a person once
looked at can still be read by its id, whether it was the server's or a save made here since
replayed. The exception is a damaged copy fetched again (`replace`, in 0.4.0): the new copy
holds only what the server sends, the saves it has are dropped, and every save kept loses its
commit ("the others' commits go with the old copy", as `GitStore::replace` says). So after a replace, a `read_at` that
names a commit only the old copy had (a save made here, or one the server has since dropped
by force) can't be read, and the base of each save read at one is lost. Where `read_at` can't
be read, the base is unknown, and an unknown base is never taken as an absent record (decided
by the owner on #10, answer 3): the comparison asks whenever what is there differs from what
the save asks, the safe direction (section 2).

### 2. Replay is one comparison

The application's part of a replay is a function of three things, with no state of its own:

```rust
pub trait Replay {
    /// Run a save's use case over the files as they are `now`, given the files it
    /// was read at (`None` where that commit can't be read).
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed;
}

pub enum Replayed {
    /// It fits: what to write, the commit's message, and whether the use case
    /// compared what it writes (the safety net, below).
    Keep { changeset: Changeset, message: String, compared: Option<Comparison> },
    /// What it asked is there already, or changes nothing. Dropped once sent,
    /// while no save in question it was read over waits (#29; from #27, "while
    /// no save before it is in question"; before it, "Dropped once sent."
    /// alone).
    Nothing,
    /// The person is asked: fields that clash, cautions to confirm, or a refusal
    /// of the rules, in the application's terms.
    Ask(Question),
    /// It could not be told, with why: the records as they are could not be
    /// read, or the intent is of a version the application does not read
    /// (#26, added then).
    Failed(String),
}
```

For a use case that changes a record that exists, the application reads the record at both
commits with the same function, the one that fills its form (its `view`), and hands the
three sides to `three_way`, which the store provides:

```rust
let was = match was_files {
    None => Base::Unknown,                  // `read_at` can't be read
    Some(files) => match view(files, key) { // as the person saw it
        None => Base::Absent,
        Some(record) => Base::Present(record),
    },
};
let now = view(now_files, key); // as it is
match three_way(was, &asked, now) {
    Unchanged       => /* nobody changed it: run the use case with `asked` */,
    AlreadyThere    => Replayed::Nothing, // now == asked
    Merged(record)  => /* run the use case with the merged record, over `now` */,
    Clash(fields)   => Replayed::Ask(/* each field: was, yours, now */),
}
```

`three_way` is generic over JSON values, field by field: a field the save left as it was
takes what is there now; a field only the save changed takes the save's; a field both
changed to the same value is fine; a field both changed differently is a clash. A record that
is gone, or one the save deletes, is the same comparison with nothing on one side. Whatever
it merges is run through the use case, so the rules check the record as it will be stored:
nothing merged is written without them.

**The base is one of three things** (decided by the owner on #10, answer 3): unknown (its
`read_at` can't be read), absent (the record was not there at `read_at`), or the record.
`three_way` takes it as such, not as an `Option`: with `Option` alone an application could
read "can't be read" as "wasn't there", and a deletion whose base is unknown would then be
dropped quietly as `Nothing`. `three_way` (#14) is built without seeing #11 to #13, where the
base is found, so it is said here. An unknown base is never taken
as an absent record: `three_way` asks about every field where the save and what is there now
differ. How the three are spelled is the build's.

**A list inside a record is compared as one value**
to start with (decided by the owner, answer 7); a `view` may later say which lists are keyed
by their items' ids.

What the one comparison covers:

| Case | Before | With the three-way |
|---|---|---|
| Nobody changed the record | replayed | `Unchanged` |
| The save reached the server before (a push in doubt, a replaced copy) | `already_there`, per use case | `AlreadyThere`; for a new record, its id is there |
| Another device changed other fields | held (`made_over`), or refused (`was`) | `Merged`, then checked by the rules |
| Another device changed the same field | held | `Clash`, naming the field and its three values |
| The record was deleted elsewhere | refused by the rules | nothing on the `now` side: asked |
| A deletion of a record changed since | held | `Clash` |
| A correction behind a log the person then changed (pilot-logbook#435) | `made_over`, after the marks | the same comparison: was 1, asked 2, now 4 |
| An app update between the save and its replay | fields read as the update would leave them, and the list's version | `was` and `now` are read by the same code at the same moment |

The last row is why nothing read in the past is stored: only the commit id is.

**Where the line is drawn.** The store never decides that two changes are compatible. It
provides the comparison, and the application's use case takes `Merged`, or treats any change
as a clash, per kind of record. Decided by the owner (answer 2): different fields of one
record are **merged without asking by default**, with the rules run on the result, and
pilot-training's training records are **strict** (any change is asked about) until someone
asks otherwise. Which kinds are strict is each application's.

**The safety net** (decided by the owner, answer 8, and built with the driver). A use case
written without the comparison would overwrite silently, as corrections did before
pilot-logbook#435. The driver knows which files changed between `read_at` and now, and which
the answered changeset writes, so it puts in question a `Keep` that writes a file changed
underneath it unless the answer says the comparison was made. Where `read_at` can't be read,
it treats as changed every file the save writes **that is there now** (decided by the owner
on #10, answer 3), so a new record with an unknown base is not put in question. How that is
spelled (a flag, or a value only `three_way` can make) is the build's.

### 3. The store replays apart, and moves the branch once

The store's principle that one step shows a change holds for the replay as a whole:

1. Fetch. If the server's branch has not moved, push the waiting commits. Done.
2. Otherwise, from the server's commit, for each waiting save in order: one whose commit the
   server has is sent. For the rest, call `Replay::replay` with the files at its `read_at`
   and the files at the tip being built. `Keep` makes a commit on that tip, on no ref.
   `Nothing` is noted, to be dropped once the push is taken (as in 0.3.0, and for the same
   reason), but not while a save in question it was read over waits (#29, below; from #27,
   "while any save before it is in question", and before it the sentence ended at "for the
   same reason"). `Ask` puts the save in question, and **the next save is still tried**.
3. In two journaled writes (decided by the owner on #12): first the refresh's own, which
   moves the server's ref and leaves what is shown alone, as an ordinary refresh does while
   saves wait; then the replay's, which writes the saves as they now stand and the server's
   ref, then moves the branch to the new tip. Only the second moves the branch.
4. Push, naming where the server's branch must still be. On `MovedOn`, go round again, up to
   the limit.

A push is noted as in doubt before it is made, and a replay settles a push in doubt before it
builds, as saves built again could be sent twice. A push that failed is in doubt only where
the server may have taken it, which is judged by how far it got, not by a list of errors
(added by #31). **No doubt** where it failed before the pack's request was begun (the name not
found, the connection refused, the certificate not checked, the token refused, or any error
status, a 5xx among them, when the server's refs were asked for), or before that request had a
connection (one not made, or a certificate that does not hold), or where the server refused
it: it reported that it did not take the ref, or answered the pack with 401 or 403. **In
doubt** where the pack's request was begun and no answer of the server's own came: a timeout, a
connection cut, a 5xx (which may be a proxy's while the server took the push), a redirect (the
pack's request follows none, as git's does not, so no request after it can be taken for it), or
an answer that does not say. A report cut off part-way stands where it had said `ok` or `ng`
for the branch. A push known not to have been taken leaves the note as it was before it.
Known, and left: a push cut off part-way, on a device whose saves and copy then come to
disagree, has no way out until the server's branch moves, as `send` is refused under a
disagreement and `start_again` while a push is in doubt.

What follows:

- **A replay that fails or is killed shows what was shown before it.** There is no state
  between.
- **A replay the application could not make stops the call, and nothing more changes**
  (#26, its answers of 19 December 2026; added then, and before it an application had only
  `Nothing`, which dropped the save, or `Ask`, which put it in question for something the
  person can't answer). `Failed` is not a question: no answer of the person's changes it, and
  the save may be fine; such a failure is nearly always about the device (the records as
  they are can't be read, or the app is older than the save), not one save. The call answers
  an error of its own kind (`Error::ReplayFailed`), with why and the id of the save that
  failed, and the try that failed writes nothing: no save is kept, dropped, put in question
  or sent by it, those before it included, and the next replay tries them all again. The
  same wherever a save is tried: arriving, an answer (its new save, and the saves tried again
  after it), and replayed apart; an answer that fails so is not made. As a round is built
  apart and the branch moved once (step 3), a failure met while building leaves the round
  unwritten, as a failure of the disk already did. Two writes stand: **the refresh's own**,
  the round's first (step 3), so the fetch is noted (when, the server's ref, the saves found
  there already) while the saves, the branch and the server are as they were; and **what an
  earlier round of the same call wrote**, on `MovedOn` (step 4): the branch and the saves are
  as it left them, and the call answers the error alone, with no result beside it. The host
  reads `waiting` after it, which holds each save in question; the call is not made one write
  (decided on #26: a failure in a later round needs another device to push records this app
  can't read between two rounds). **Known, and left**: while the failure lasts, why the other
  saves are in question is not answered, as the error comes alone and `waiting.json` keeps no
  question. Nothing is lost: the questions come back with the next replay once the failure is
  gone, and an application can ask its own `Replay` again meanwhile. **A save that fails every
  time can be let go**: the person may drop a save to be tried by the id the error names
  (`drop_save`), so that it does not hold every send and answer; a save on the branch (one
  with a commit) is refused, and is first made to be tried by `start_again`, which keeps every
  save. **A drop tries no save**
  (#26, its second review's answers), whether the save is in question or to be tried: it
  removes the save and writes `waiting.json` alone, so it can't fail on another save, and two
  saves that both fail can each be dropped. It answers the ids of the saves still in
  question, and no question, as none is asked; and the ids of the saves still to be tried,
  which the application replays as soon as it can, as after a `start_again` (#26, its third
  review's answers). A save that came to nothing and was held behind the one dropped (#27,
  narrowed by #29), or held as it arrived (`Saved::Held`, #29), is among them: left untried,
  it would be tried by a later replay over whatever is there then, and could undo what the
  person saved meanwhile at the same path. **The drop does not remove it itself, a known item
  that stands** (#26). `waiting.json` marks a save that came to nothing exactly as it marks
  one never tried (after a `start_again` or a `replace`: no commit, not in question), and
  removing those would lose real saves. #29 tried noting in the file which saves to be tried
  came to nothing, and over which tip, so that a drop could remove those that nothing held
  any more; three reviews of it (#34) each found a place that moves the branch and a save the
  drop could then lose, so it was taken out of 0.6.0 (#29, its answers of 19 December 2026 on
  the second review of part 2: "If this round's review still finds a lost save, take the
  drop's removal out of 0.6.0 and leave #26's known item standing").
- **A waiting save is a commit on the branch, in question, or to be tried.** "To be planned
  again" goes, and with it the need for an application to plan the waiting saves over the
  files on every read. A read is the branch's commit. A save **to be tried** has no commit
  here and is not in question; in the file it is spelled as version 1 spells it already,
  `commit: null` (decided by the owner on #10, answer 1). The case is real: a `Nothing` save
  (0.3.0's `SentAlready`) can't be dropped until the push is taken, since it may be "already
  there" only because of waiting saves ahead of it not yet sent; a replace leaves the saves it
  keeps with no commit; and a save whose commit is not in the copy (a `waiting.json` newer
  than the copy) waits for the next refresh, as now; if the server lacks it, it is then to be
  tried. A save to be tried is not shown among the records. It is tried at the next answer
  or replay, not at the store's next operation of any kind: arriving (`put`) tries no other
  save (decided by the owner on #13). So after a replace or a `start_again`, an application
  replays at once (`replay_apart`).
- **A save's intent and `read_at` never change.** A replay is a pure function of them and of
  what is there, so any round can be run again, and nothing records which round's answer
  stands. An application migrates an intent on every read and never writes it back (decided
  by the owner on #10, answer 4).
- **A save in question keeps back only what depends on it** (decided by the owner, answer
  4). A later save about another record fits and is sent. One that corrects a record the save
  in question would have made finds nothing there and is asked about, marked as depending on
  the earlier one (`depends_on`). After an answer in another's place, every save in question
  is tried again. After a drop none is (#26; until then a drop tried them all again too): a
  save that depended on the one dropped is left as it was, its `depends_on` naming a save no
  longer waiting, which an application reads as none, and is asked again at the next replay
  or answer in another's place. A save held to be tried behind it (below) is answered among
  those still to be tried, for the application to replay at once. No save is lost by it.
  **A save that comes to nothing is not dropped while a save in question it was read over
  waits** (#27, its answers of 19 December 2026, narrowed by #29, its answers of that day;
  before #27 such a save was dropped once the push was taken, whatever was in question, and
  from #27 to #29 it was held behind any save in question before it, whichever record either
  was about, as which save was read over which could not be told while a save's id was its
  first commit). A deletion of a record that a save in question makes finds nothing there, so
  it is `Nothing`; dropped, the record would be back once the person kept the save that made
  it, and nothing would say so. It stays to be tried, the state that exists (no commit, not in
  question, so nobody is asked about it, and `waiting` lists it as any save to be tried), and
  is tried again at the next replay and after every answer in another's place: with the save
  in question kept it deletes the record, and with that one dropped it goes. It holds for any
  save that comes to nothing: the store can't tell a deletion from another save. **Read over**
  is that the save's `read_at` has, at or behind it, a commit that has carried the save in
  question: one of the commits noted with it (its first, and each a replay made of it again)
  or of the save it answered, if it is an answer in another's place. Each save has an id of
  the store's own, tied to no commit, so the commits noted with it are kept however often it
  is committed again, and after a `replace`. A save about another record, made while that one
  was in question, is dropped as before #27. **Where it can't be told, it is held**, as losing a
  save is worse than trying it late: the save has no `read_at`, or that commit is not in the
  copy (after a `replace`), or the commits that carried the save in question were not all
  noted, as it, or a save it answered, was kept before 0.6.0 (`not_all_noted`). **The saves
  are kept in the order they were tried**, the tip's: after an answer in another's place,
  those on the branch, then the answer, then each save tried after it, whatever it came to.
  So the next replay tries each over what it was tried over before, and a save in question is
  always before a save it holds, as a save is read over only saves already on the tip. (Until
  #29 a save that fitted after an answer went after every save left in question or
  to be tried, so a save asked about over it was tried before it at the next replay.) **What
  holding costs**: a save held is
  tried later, over whatever is there then. One whose record was since changed is asked about.
  One whose record was deleted elsewhere and made again with the same content at the same path
  is carried out with no one asked, as comparing by content gives wherever the two changes
  arrive together; holding makes the time in which that can happen longer. Records are named
  by ids made once, so it takes a record restored by hand. Nothing changes in what `Replay`
  answers (no path on `Nothing`, no `Comparison`). **Arriving, the same** (#29): a save that
  comes to nothing as it arrives (`put`, or the new intent of `in_place_of`), read over a save
  in question, is kept to be tried, with an id of its own, and answered `Saved::Held` with it,
  so that it is tried again when that save is answered (decided on #29: a new answer, as
  "nothing" for a save still waiting would mislead an application). Read before that save was
  made, it is `Nothing`, as before. (Until #29 it was not written at all, and so was lost.)
  Dependence is found by the comparison, not assumed from the order, and is marked by the
  path its question names (decided by the owner on #12): a save put in question depends on
  the nearest earlier save in question whose first commit wrote or deleted the file at that
  path, and on none where that commit is not in the copy, or the question names no path. This replaces "hold
  everything after the first", answered "yes, for now" on pilot-logbook#440.
- **Saved again is the person's last word** (#69, its answers of 22 December 2026; until then
  a save waiting was always taken as later than the save in question before it, and could
  replace the answer unasked). Any save still waiting when an answer in another's place is
  given is asked about, and not kept, where it would change something the answer itself wrote,
  whether or not it was ever held. One that touches nothing the answer wrote is carried out as
  before. So is a deletion of a record that the save answered had made (#29), and only that: one
  of a record there before is asked about. A correction of a record that the save answered had
  made, made over that save, is carried out in each field that the answer left as that save had
  it, and asked about where the answer changed it (#77, decided on pilot-logbook#580 on
  23 December 2026), or where the record was there already when an answer was given, as another
  device may have made it too. A save made after the answer is the person's later word, and is never
  asked about for it; a later answer stands over an earlier one. A save that
  was already a commit when the answer was given was shown to the person, and the answer was
  given over it: it stays before the answer, and is asked about only if it would come to be
  written after it. It holds over later replays and after a restart. What the answer wrote
  is told by comparing its commit, field by field, in the stored files, and a record moved to
  another file by its `id`. Where it can't be told, the save is asked about.
- **An older value is asked about before it replaces a newer one** (#89, the owner's
  answers of 23 and 24 December 2026; until then it did so unasked).
  - **A save waiting with no commit** (in question, or to be tried) is asked about where it would
    change what an ordinary save made since wrote, just as for an answer made since. Made since
    are one that arrives while it waits so, and one saved after it that a replay keeps while
    putting it in question. A list that keeps what was changed in it since is no reason to ask.
- **An answer replaces only what the person was shown** (#80, the owner's answers of
  24 December 2026; until then it did so unasked). An answer is asked about once more where it
  would replace anything that was changed since the save it answers was read, and that no question
  showed. Whether the answer's value is older or new makes no difference, and the store does not
  work out which it is: the way built first did, by looking for the value in the history, and each
  review found another place that a value could have come from.
  - **Changed** is: not what was there at the save's `read_at`. A value that others changed and
    changed back is what the person read, and is not asked about; one that the person put back
    themselves, by a save made since or an answer to another, is. A field that the answer leaves as
    it is is not asked about, whoever changed it.
  - **Where the store can't tell, it asks**, once: a list with an `id` twice is compared whole, and
    where the `read_at` can't be read, everything is taken to be changed. So where a caution on a
    new record is confirmed after a damaged copy was fetched again, it is asked about once more, as
    the record may have been there, and deleted since; the question says why, and the same answer
    is then taken. With the copy whole, it is taken at once.
  - **Shown** is what a question named, with the value it said is there now, while that still is.
    Nothing else is taken to be shown for being tied to it. The save's own question counts as it was
    last worked out, and so does each question about an answer to it. A caution shows nothing, and
    that a record is gone shows that, while it is gone. A value once shown, in a question about an
    answer, stays shown while the save is in question, though it was changed and put back meanwhile.
  - **In the ordinary clash nothing is new**: the question named what was changed, so one's own value,
    or a third one, is taken at once.
  - **It ends.** The store's question names every such value together (the application's own, where
    its comparison asks about the answer first, may come before it), and the store notes them on the save
    (`asked` and `asked_of_answers` in `waiting.json`, which older versions ignore and leave out).
    So the same answer is taken the next time. Only a further change to one of them has it asked
    about again, and the save can always be dropped. Where what was changed can't be told, and a
    question has said so, a record that is not there is asked about again only if it was there then
    (`not_known_at`): an application may make a new record's `id` anew at each try, which would be
    asked about for ever.
  - **An application shows that question**, with every field of it, before the answer can be given
    again: the second time the store takes it as confirmed. The save's own question need not name
    those fields.
  - **An ordinary save is left alone.** Older values in one, sent as read at a newer commit, are
    taken as the person's word, as the store has nothing to tell them from an honest correction by:
    `read_at` is the commit that the form was filled from.
- **Arriving, answering and sending are one operation**: try to put this save on the tip. A
  new save is replayed over the branch with its `read_at`; if it is asked about on arrival,
  nothing is kept and the page asks then and there, as pilot-logbook#475 settled. An answer
  is the same call, in place of the save in question. A drop is not (#26): it removes the save
  and tries none.
- **An answer needs no server.** Nothing in it fetches: it is a commit here, sent with the
  rest.
- **Why a save is in question is kept nowhere.** It is what `Replay::replay` answers for it
  now, worked out when `waiting` is asked (and cached in memory if that is slow).
- **An answer's `read_at` is the commit whose record the answer was made over.** The
  rule is in `in_place_of`'s doc comment (`crates/git-data-store/src/driver.rs`). So a change
  from another device while the person answers is seen: the gap in pilot-logbook#475 closes.
  (Until #82: "An answer carries the commit the panel was showing, as any save does". The
  question's commit moves forward at every replay, so older values read there undid later
  changes unasked.)
- **A save in question is shown only in the panel that asks about it**, not among the
  records (decided by the owner, answer 3). It is not in the records yet, and may never be as
  written; showing it would keep the overlay this removes.

`start_again` stays for what it is still needed for: the way out of a disagreement between
`waiting.json` and the copy, which is the person's to decide.

### 4. Asking the person, in one form

A `Question` is the same wherever it is raised (on arrival, on replay, on an answer), and the
store gives it one outline, which every application spells alike:

```json
{ "kind": "clash" | "cautions" | "refused" | "gone",
  "why": "<the application's words>",
  "path": "<the record it is about, if it is about one>",
  "fields": [ { "field": ["landings"], "was": 1, "yours": 2, "now": 4 } ],
  "read_at": "<the commit this was worked out at>",
  "depends_on": "<an earlier save in question, if there is one>" }
```

The answers are those pilot-logbook settled on pilot-logbook#427 and pilot-logbook#435, and need
nothing new: **drop it**; **save again in its place** (the form filled from what was asked,
over the record as it is now, the clashing fields marked; confirming cautions is this too);
and, for a deletion, **delete it as it is**. An application's calls are each save by its
name, `waiting`, `send`, a save `in_place_of` one in question, and `answer`: a drop or a
confirmation.

### 5. Where each part lives

| Part | Where |
|---|---|
| The copy, the transport, commits, the journal, damage | the store, as now |
| `read_at` kept with each save; reading the files at a commit; that nothing is removed from the copy | the store, new |
| The driver of section 3, in place of `GitStore::replay`, `start_again` before a replay, and `sent_already` | the store, replacing 0.3.0's driver |
| `three_way` and `Question`, and the answers a host passes on (`saved`, `waiting`, `question`) as typed values that serialise one way | the store, a module of it |
| Use cases; one `view` per editable record; whether a kind of record merges or is strict; ids kept when a save is made in place of another; wording | each application |

It stays one crate. The store has just folded its second crate back in (0.4.0), the driver
is already here, and the comparison is small. If a consumer comes to want the store without
the driver, it is split then.

## Consequences

For the store, as 0.5.0, breaking (decided by the owner, answer 5: built first, and used by
pilot-training; pilot-logbook moves after its release and pilot-logbook#469):

- **`waiting.json` version 2** (#11): each save gains `read_at`, `act` is renamed `intent`,
  and a save in question is marked so where it now has no commit; a save to be tried keeps
  `commit: null`. Version 1 is still read, through a migration that renames `act` to `intent`
  and gives each save no `read_at`, so its base is unknown (decided by the owner on #10,
  answer 2). No `read_at` is derived from the parent of a save's commit: with two users, no
  waiting corrections are expected.
- **`GitStore::files_at(commit)`** and the full id of the branch's commit (#11).
- **The driver** of section 3 (#12), then arriving, answering and the safety net (#13), with
  `Replay`, `Replayed` and `Question`. #12 is the proof of the design: it stops and says so
  if the design does not hold.
- **`three_way`** (#14).
- **The old replay goes** (`GitStore::replay` as it is, `sent_already`, "to be planned
  again"), the instructions gain "nothing is removed from the copy", with a test, and the
  journal's table its new row; this ADR is accepted, and 0.5.0 released (#15). 0.3.0's driver
  has one consumer.

For the applications:

- **pilot-training** adopts this in an ADR of its own (pilot-training#30), superseding its
  answers of 2026-12-17 that a correction carries `was`. Every read answers `read_at`, and
  its first correction is written with a `view` and the comparison.
- **pilot-logbook** moves after its release: `correct_entry`, `correct_session` and
  `delete_entry` compare through `entry_to_correct`'s view; `correct_pilot` and
  `correct_aircraft` take `was` from the files at `read_at`, not from the request.
  `ENTRY_FIELDS`, `version_of`, `entry_version`, `changed_since`, `already_there`, `Hold`,
  `Instead` and `shown.rs` go. `changed_before` and `changed_since` become one kind. A
  pointer to this ADR goes in its `rust/api/INSTRUCTIONS.md` (answer 10).

## What this does not solve

- **An intent is still spelled by the application version that made it.** If a call's shape
  changes while saves wait, the application migrates each intent on every read and never
  writes it back, so it keeps its reader for an old intent shape for as long as a save of that
  shape could still be waiting (decided by the owner on #10, answer 4).
- **A base lost in a replace stays lost.** After a replace, a save read at a commit only the
  old copy had has an unknown base, so it is asked about wherever what is there differs from
  what it asks (decided by the owner on #10, answer 3). The replace does not carry the
  `read_at` commits into the new copy; a replace happens only to a damaged copy.
- **Nothing on the server checks the rules.** Anyone who can push can store what the rules
  would refuse. That matters once a school's repository has several writers; a check run by
  the repository's host on each push is the usual answer, and a later issue.
- **Saves to be tried after a `start_again` with no server.** Until the next replay or
  answer they are not shown, and a `put` made meanwhile is sent ahead of them (decided by the
  owner on #15, answer (a)). Nothing is written over silently: they are compared when they
  are next replayed, and `waiting` still lists them.
- **Contention.** A replay that keeps meeting `MovedOn` still stops at its limit and waits.
- **Who made a save.** A commit's author is what the device says it is. Worth its own look
  before training records carry weight.

## Not yet verified

- The store's part is built (#11 to #15), and no application uses it yet. What it removes
  from pilot-logbook is from reading the code, not from removing it.
- That no object is ever removed from the copy, a reading of `packing.rs` and `start_again`,
  is stated in the store's instructions and tested (#15:
  `a_commit_off_every_ref_is_still_read_after_packing`).
- The journal gained the replay's write and lost `start_again` as a step of every replay;
  each stop point is worked through as the store's tests do (#12).
- Reading the files at `read_at` and at the tip for each replayed save costs reads; expected
  to be cheaper than planning every save again, unmeasured.
- pilot-logbook's view of an entry (`entry_to_correct`) and the request of `correct_entry`
  are not the same shape today (`to_correct` converts one to the other). The comparison needs
  them in one shape: believed a small mapping, not promised.

## Prior work

Nothing on crates.io does this job (the owner's finding on pilot-logbook#440). The last three
rows are from what was already known of them, not read again for the proposal.

| Work | What it does | What it says for us |
|---|---|---|
| [Replicache](https://doc.replicache.dev/concepts/how-it-works) (and its successor Zero) | A mutation is a named function with its arguments, kept in a pending queue. When new server state arrives, the pending mutations are undone, the server's state applied, and they are run again on top, shown atomically. Conflicts are settled by the mutator's own code; ids are passed in, never made inside, as mutators run more than once. | The closest match: pilot-logbook#440's design is this one, found independently, with git as the transport. It confirms replay over merging states, ids made once, and one atomic step to show the result. It leaves "did what I read change?" to each mutator, the part these applications found costly. |
| [CouchDB](https://docs.couchdb.org/en/latest/replication/conflicts.html) and [PouchDB](https://pouchdb.com/guides/conflicts.html) | A write names the revision it was made over (`_rev`) and is refused with a 409 if that is superseded. Replication keeps both sides of a conflict for the application to resolve. | `made_over` is this, per document. A [write-up on automatic resolution](https://neighbourhood.ie/blog/2024/12/11/automatic-conflict-resolution) notes that a real resolution needs the base revision as well as the two sides, that compaction can throw the base away, and that what a three-way can't settle goes to a person. Git never throws the base away. |
| [Dolt](https://dolthub.com/blog/2024-06-19-threeway-merge) | A git-like SQL database. Merges are three-way at the level of a cell. A merge with no conflict can still break a constraint, so [violations are a second list](https://docs.dolthub.com/sql-reference/version-control/merges) to clear before committing. | Field-level three-way merging is practical. It also shows the owner's objection on pilot-logbook#440 in a real system: merging states can make one the rules refuse. Replaying through the rules checks in the same step. |
| [git-bug](https://github.com/MichaelMure/git-bug/blob/master/doc/model.md) | Stores operations, not state, in git commits, one chain per entity. A merge is a rebase of local operations onto the remote chain. | The stored files stop being plain records: the state is only what replaying every operation gives. That gives up a repository of plain JSON files. |
| [Jujutsu](https://github.com/jj-vcs/jj) | A rebase never stops at a conflict: the conflict is recorded in the commit, and descendants are rebased anyway. | A save in question should not stop the saves after it that have nothing to do with it. |
| [Local-first software](https://www.inkandswitch.com/local-first/) and CRDTs such as Automerge | Data structures that merge automatically without a server. | They suit free-form documents edited together. They can't refuse a merged state the rules forbid, the stored form is the library's own, and a record with regulatory meaning wants a person asked, not a silent winner. |
| JSON Patch (RFC 6902) | A patch can carry `test` operations: apply this change only if the field still holds this value. | A correction as "these fields, from these values to these" is a known form. The three-way computes it instead of storing it. |
| HTTP conditional requests (`ETag`, `If-Match`) | A write names the version it was made over, as an opaque token the server gave with the read. | The form `made_over` already has. This keeps the round trip and changes what the token is. |
