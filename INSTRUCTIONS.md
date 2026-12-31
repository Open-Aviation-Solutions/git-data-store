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
before changing what the crate holds.

## Purpose and scope

The store keeps any application's files. Nothing in it is one application's:
not its records, its layout, its rules, or its wording. What a save changes
is decided by the application and handed to the store as a changeset; what a
save meant (its intent, kept beside the copy until it is sent, so that it can
be replayed) is opaque text to the store, versioned by each application.

The crate may also sign in to the server that holds the repository, as the
optional feature `sign-in`, off by default (git-data-store#61): the device
flow, for any server that has it. The client id is each application's, and so
is where the sign-in is kept. GitHub's own part is apart from that: its
addresses, and what a sign-in reaches there, as data
(git-data-store#62).

What a person is shown of the store is no part of the crate: it is the page's
package, in `web/`. Out of scope of both (do not add here): an application's
stored format or layout, and its rules.

## Decisions

What shapes more than one change is recorded in [`ADRs/`](ADRs/README.md),
with why it was made: read the ADRs before changing what they decided. How
saves are replayed from 0.5.0 on (each save read at a commit, compared three
ways, and the branch moved once) is
[ADR 0001](ADRs/0001-saves-read-at-a-commit.md).

## The crate

One crate, **`git-data-store`** (`crates/git-data-store`), at the workspace's
version (`Cargo.toml`'s `[workspace.package]`). Its `rust-version` is what
gitoxide needs. How it works, what holds, and what to watch for in a release
of gitoxide are in its own
[`INSTRUCTIONS.md`](crates/git-data-store/INSTRUCTIONS.md): read it before
changing the store.

The files types (`StoredFile`, `Changeset`) and the patterns
(`pattern_matches`, `pattern_prefix`, `pattern_covers`) were a second crate,
`git-data-store-changeset`, from 0.1.0 to 0.3.0, while pilot-logbook's rules
were compiled to wasm for its page and could not take git or the network. Once
they no longer were
([pilot-logbook#459](https://github.com/Open-Aviation-Solutions/pilot-logbook/issues/459)),
it was folded back into `git-data-store` and retired in 0.4.0
([pilot-logbook#469](https://github.com/Open-Aviation-Solutions/pilot-logbook/issues/469)):
it gets no more releases.

Matching a path and covering a pattern read `**` the same way, through one
function (`segments_match`), so that the two cannot come to differ: a pattern
said to cover another whose files it does not all match would lose files.
Keep it that way.

## The page's package

**`@open-aviation-solutions/git-data-store-ui`** (`web/`), in TypeScript: the
page's side of the store, written once for every application
([ADR 0002](ADRs/0002-the-pages-side-written-once.md)). It is not published yet.
Its own [`INSTRUCTIONS.md`](web/INSTRUCTIONS.md) says how it is built, tested and
published. It shares its major and minor version with the crate, and each has
its own patch: a test in `web/` holds them together. A change to how the crate
spells a sync state or a failure's kind changes what the package reads, in the
same pull request: `make web-spelling`, then what its tests ask for.

## Conventions

- **Discuss before implementing** non-trivial design changes, on an issue.
- **The MPL notice heads each file** in `src/`, `tests/`, each TypeScript file of
  `web/`, the `Makefile`, each `Cargo.toml` and the workflows (the licence's Exhibit A, in that
  file's comment syntax); `addlicense -l mpl <file>` adds it.
  `make license-check`, part of `make check`, runs `addlicense -check` over the
  tracked files, which fails on a Rust, TypeScript, TOML or YAML file with no licence
  header, though it does not check that the header is the MPL's wording. It
  does not check the `Makefile`, which it does not recognise.
- **The crate's `LICENSE` is a link** to the repository's, so that the
  crate's package holds the licence.

## Consumers

- `pilot-logbook` (its rules, its API and its local server), by a caret range.
- `pilot-logbook-tauri`, by an exact version, with `pilot-logbook-api` by a release's tag.
- `pilot-training`, by a caret range, with the `sign-in` feature.
- `pilot-training-tauri`, which names no version of it: it takes it through
  `pilot-training-api`, pinned to a commit of pilot-training.
- `checklist`, by a caret range.
- `checklist-tauri`, which names no version of it: it takes it through `checklist-api`, pinned
  to a commit of checklist.

Choose the best API, not the compatible one: while the crate is on `0.x`, a
breaking change is fine, landed with a matching pull request in each
consumer.

While on `0.x`, a breaking release bumps the minor version (`0.4.0`), and a
compatible one the patch. Breaking includes a change to the API and any change
that could alter what a consumer stores or reads: the copy's layout on the
device, the file of waiting saves, and the commits a save makes. Consumers
take the crate by a caret range (`^0.4.0`), not pinned exactly, so that a
build with several of them has one copy of it; a cargo update then takes up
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
- **0.4.0**: `git-data-store-changeset` folded back into `git-data-store` and retired
  (pilot-logbook#469). Its types and patterns are `git-data-store`'s own, under the same
  names; a consumer takes them from `git-data-store` alone.
- **0.5.0**: saves read at a commit and replayed as a three-way comparison
  ([ADR 0001](ADRs/0001-saves-read-at-a-commit.md), pilot-training#29; git-data-store#10 to
  #15). `waiting.json` is version 2 (each save's `read_at`, `intent` for `act`, saves in
  question; version 1 is still read); `commit` and `files_at`; `three_way`; the driver,
  `replay_apart` with `Replay`, `Replayed` and `Question`, which builds the saves apart and
  moves the branch once; `put`, `in_place_of` and `drop_in_question`; and what a host passes
  on (`Saved`, `Waiting`, `Question`) spelled one way through serde. Breaking: 0.3.0's
  `GitStore::replay`, its `Replay`, `Replayed`, `Held` and `Replays`, `sent_already`, and the
  public `keep` (with `Kept`) go; a save arrives through `put`, and one to be tried is tried
  at the next replay or answer. `start_again` stays, as the way out of a disagreement.
  Nothing is removed from the copy's storage, which is now said and tested.
- **0.5.1**: a save that comes to nothing is not dropped while any save before it is in
  question (git-data-store#27, amending ADR 0001): it stays to be tried, and is tried again at
  the next replay and after every answer, so that a deletion of a record a save in question
  makes is not lost. Nothing in the API or in `waiting.json` changed. Known: a held deletion
  deletes a record deleted and made again with the same content while it was held, with no
  one asked (the cost of holding every such save); and such a save as it arrives is still
  lost. That, and holding only a save read over the one in question, are git-data-store#29
  (0.6.0).
- **0.6.0** (19 December 2026). **Breaking**: `Replayed::Failed` and `Error::ReplayFailed`
  (#26); `drop_in_question` is `drop_save`, takes no token or `Replay`, and answers
  `Dropped` (#26); a save's id is no longer a commit's (#29); `waiting.json` is version 3, and
  a file of version 3 is refused by 0.5 (#29); `Saved::Held` (#29). Nothing else breaks:
  #31's change to a failed push is not breaking. **Known**: #26's held save after a drop,
  which a drop does not remove and `Dropped` answers in `to_be_tried`; and #31's push cut off
  part-way, under a disagreement, which stays in doubt. Each is said where it comes below.
  In full: a replay the application could not make stops the whole
  call, and nothing more changes (git-data-store#26, amending ADR 0001). `Replayed::Failed`,
  with why, a fourth answer of `Replay::replay`, whose signature is unchanged; the call
  answers `Error::ReplayFailed { save, why }`, naming the save that failed, and the try that
  failed writes nothing, wherever a save is tried (`put`, `in_place_of` and the saves tried
  again after it, `replay_apart`). What an earlier round of `replay_apart` wrote, and the
  round's refresh, stand: the host reads `waiting` after the error. `drop_in_question` is
  renamed **`drop_save`**: it also drops a save to be tried, by the id the error names, and
  refuses a save on the branch; and **a drop tries no save**: it removes the save and writes
  `waiting.json` alone, answering `Dropped`, the ids still in question and the ids still to be
  tried, which the application replays as soon as it can (a save that came to nothing, held
  behind the one dropped, among them); the rest, a save that depended on the one dropped among
  them, are tried at that replay or an answer in another's place. Breaking: a new kind of `Error`, for an
  application that matches every kind; a new answer of `Replayed`, for one that matches every
  answer; and `drop_in_question(token, save, app)` becomes `drop_save(save)`, takes no token or
  `Replay`, and answers `Dropped`, not `Put`. Known: while a replay fails, why the other saves are in question is not answered.
  **`waiting.json` is version 3** (git-data-store#29, the first part): each save has an id of
  the store's own, tied to no commit, `commits`, every commit that has carried it (its first,
  then each a replay or an answer made of it again), and `answered`, those of the save it was
  kept in place of. Version 2 is read through `from_version_2`, each save keeping its id, its first
  commit's; a file of version 3 is refused by 0.5. Breaking: the file, and the id `Saved::Kept`
  and `WaitingSave` answer for a new save, which is no longer its commit's. Nothing it does
  changed. **Then the rest of git-data-store#29** (amending ADR 0001): a save that came to
  nothing is held only while a save in question **it was read over** waits (its `read_at` has
  a commit that carried that save, its own or the one it answered, at or behind it), and where
  that can't be told (no `read_at`, its commit not here, or a save in question whose commits
  were not all noted, as it, or a save it answered, was kept before 0.6.0: the new
  `not_all_noted` in `waiting.json`) it is held; one that comes to nothing **as it arrives**, read over a save in
  question, is kept to be tried and answered **`Saved::Held { save }`** (`{"held": {"save"}}`);
  and after an answer in another's place the saves stay in the order they were tried (the
  tip's), not with those that fitted after the rest. Breaking: a new answer of `Saved`, for an
  application that matches every answer. Known no more: the arrival case listed in 0.5.1, and
  the cost of holding a save about another record behind any save in question. **Known, and
  standing (git-data-store#26)**: a drop removes no save that came to nothing and was held
  behind the one dropped, or held as it arrived; `Dropped` answers it among those to be tried,
  and left untried it could undo what the person saves meanwhile at the same path. Removing it
  was tried for #29 (in #34) and taken out of 0.6.0 after three reviews each found a save it
  could lose (#29's answers of 19 December 2026, on the second review of part 2).
  A push known not to have been taken leaves no doubt (git-data-store#31, amending ADR 0001,
  closing #8): one that failed before the pack's request was begun, or that the server
  refused (its report, or 401 or 403 to the pack), so that `start_again` is not refused for it
  under a disagreement; one cut off once the pack's request was begun, before its report said
  `ok` or `ng`, or answered with a 5xx or a redirect, stays in doubt. Not breaking.
  It changes nothing in `waiting.json`.
- **0.7.0** (20 December 2026). **Breaking**: four new kinds of `Error`
  (`HasOtherHistory`, `Connecting { url, why }`, `Disconnecting { url, why }`,
  `SavesNotInHistory`); and a `connect` or `disconnect` journal in `waiting.json`, still
  version 3, which 0.6 refuses. **New**: `GitStore::connect(token, on_progress)` (#38, #42),
  `GitStore::disconnect` (#39) and `GitStore::copy_here` with `CopyHere` (#40). **Known**: a
  connect holds the whole history it sends in memory, about 140 MB for 1,000 saves over 2,000
  records (sending it a part at a time is the rest of #42); and an empty repository whose
  `HEAD` names a branch other than `main` gets `main`. In full: a copy started on the device
  connected to a repository, and its history sent there (git-data-store#38):
  `GitStore::connect`, given a token and an `on_progress` (`Progress`, as `refresh` takes it;
  it is told `Sending commits: 0 of {total}` as the push starts, and nothing when there is
  nothing to send), over a copy started here and a
  store whose settings name the repository. With no branch on the server, the whole history is
  sent and `main` made there; with `main` at a commit of the copy's history, the rest; with
  anything else, the new `Error::HasOtherHistory`, and nothing is sent or changed. The copy is
  then the repository's, as a clone would have left it. An application calls `connect` again
  before anything else while one it started has not answered; a store with no address answers
  the new `Error::Connecting` over a copy a `connect` was stopped in once its history was sent.
  **Then a repository's copy disconnected, and kept as one started on the device**
  (git-data-store#39): `GitStore::disconnect`, with no token, over the settings' repository's
  copy. Nothing is fetched or sent; the records and their history stay, the saves waiting that
  are commits among it, no longer waiting; and the copy is then one started here, which
  `connect` connects again. Refused while a save waiting is not in the history, with the new
  `Error::SavesNotInHistory` naming how many, and under a disagreement or with a push in
  doubt, or while the copy's history is not on where the server's branch was last fetched
  (refresh, and replay, first). An application calls `disconnect` again before anything else
  while one it started has not answered: until it is finished, every other call over the copy
  answers the new `Error::Disconnecting`, with the repository's address (`url`).
  **Then what the copy here is, for a host** (git-data-store#40): `GitStore::copy_here` is
  public, answering the new `CopyHere` (`None`, `Repository`, `Started` or `Damaged`, spelled
  in lower case through serde), by the rule it had, and taking the place's lock. A host asks
  it, and not `holds_repository` with `exists`, to know what is here. `Error::Connecting` is
  `{ url, why }`, the shape of `Error::Disconnecting`, so that the address to connect again
  with is a value. `copy_here` asked from within a call over the copy (a refresh's `Progress`,
  `in_place_of`'s `intent`) answers an error rather than waiting for ever, and a callback asks
  nothing of the store. A copy a refresh set aside and could not put back is an error, not
  none, and is not removed.
  **Breaking**: the four new kinds of `Error`, for an application that matches every kind;
  and `waiting.json` may hold a `connect` or `disconnect` journal between a kill and the next
  use, which 0.6 refuses. Nothing else changed.
- **0.7.1** (20 December 2026): `connect` sends the history a part at a time, a hundred commits to a push, so
  that a long one fits in a phone's memory: a part's objects, about 14 MB for 100 saves over
  2,000 records, are held at once, and no longer the whole history's (git-data-store#42).
  Stopped between parts, the next `connect` sends only the rest, and a branch moved by another
  between parts is `HasOtherHistory`. `on_progress` is told `Sending commits: {sent} of
  {total}` after each part, as well as `0 of {total}` as the push starts, so a host that shows
  progress sees more than one line for a connect, the last `{total} of {total}`. Nothing a host
  calls changed, and nothing it stores.
- **0.8.0** (21 December 2026). **New**: `GitStore::refresh_if_replacing_started`, a take the
  caller allows to replace a copy started on the device, only once `accept` has taken the
  repository's copy fetched apart; a refusal or a failed fetch leaves the copy started here as
  it was (git-data-store#49, for pilot-logbook#512). And `GitStore::sync_state`, answering
  `SyncState`: the one state a host shows (`damaged`, `none`, `on_this_device`, `disagreement`
  with `why`, `in_doubt`, `in_question`, `waiting` or `synced`, the first that holds), with the
  counts of saves waiting and in question and the times last fetched and backed up beside it,
  read under the place's lock in one go (git-data-store#50, for pilot-logbook#520). Nothing
  stored changed, and nothing that was there changed in what it answers but this: **where the
  system fails to read the copy** (not damage, which is still answered as before), `waiting`,
  and `read` and `list` of `Files`, now answer the error, where they answered the
  disagreement "the copy here can't be read" or no files (#50). `refresh` and `refresh_if`
  still refuse a copy started here, and `copy_here` answers as before.
- **0.9.0** (21 December 2026), breaking (git-data-store#54, for
  pilot-logbook#526). **Breaking**: eight new kinds of `Error`, and `Other` narrowed. Each
  refusal of `disconnect` that was `Other` is a kind of its own: `CommitNotHere`,
  `Disagreement`, `InDoubt`, `NotOnServersBranch`, `OtherRepository` and `NoCopy` (with
  `SavesNotInHistory` and `Damaged`, as before). A disagreement and a push in doubt are
  `Disagreement` and `InDoubt` wherever a call is refused for them (`apply`, `send`, `put`,
  `drop_save` and `replay_apart`; `start_again` for a push in doubt), not only in
  `disconnect`. A failure of the
  system's (`is_the_systems`: a full disk, a file or directory that can't be written or
  read) is the new `Error::Disk` wherever it is met, where it was `Other`, which stays for
  what is none of the kinds. **New**: `GitStore::may_disconnect`, which answers the error
  `disconnect` would, or none, under the place's lock with nothing changed, through the
  checks `disconnect` makes itself. Nothing stored changed.
- **0.10.0**: signing in, as the optional feature `sign-in`, off by default. **New**, with the
  feature alone: `sign_in::SignIn`, the device flow for any server that has it, with a token
  good now, renewed once and kept by the host's own `Keep` before it is handed out
  (git-data-store#61, designed there); and `sign_in::github`, GitHub's addresses, and what a
  sign-in reaches there (the account, and each installation of the application's App that GitHub
  lists, with its repositories, or that it is suspended or could not be read), as data
  (git-data-store#62). **Known**: an organisation that uses single sign-on may be missing from
  that list, with nothing to say so, where the person had no session with it as they authorised
  the App. Nothing breaks: without the feature the crate is 0.9.0's, with the same dependencies,
  and nothing stored changed.
- **0.11.0**, breaking (git-data-store#69): an answer to a save in question stands.
  **Breaking**, with no public item changed, as it changes which commits a save makes: a save
  still waiting when an answer is given in another's place (`in_place_of`) is asked about, and
  not kept, where it would change something the answer wrote, whether or not it was held;
  before, it could replace the answer unasked. A deletion of such a record is carried out only
  where the save answered had made it. A save already a commit then stays before the answer,
  and one made after the answer is as before. **A consumer** that asks its own rules again
  why a save is in question, where they would keep it, is to ask them with no base too, or
  the question shows without its fields (pilot-training#149, pilot-logbook#580). Each save in
  `waiting.json` gains `answers`, and the version stays 3: a file from 0.10.0 or 0.9.0 is read
  with none noted, so an answer given on either is not known; and both read the new file,
  drop the field when they next write it, and then replace an answer as before. **Known**: the
  cases where a save still changes an answer unasked, or is asked about though it needn't be,
  are listed in the [crate's instructions](crates/git-data-store/INSTRUCTIONS.md), under
  "Known, and left".
- **0.12.0**, breaking (git-data-store#77): a correction of a record made offline is carried out
  once the save that made the record is answered. **Known: a person's own correction can be lost
  with nobody asked** (rows 41 to 43 of git-data-store#79's table). They correct two fields of a
  record offline, one after the other; another device changes the first; the next send asks
  about the first correction, and merges and sends the second. An answer to the first that holds
  the older value of the second field, read at the commit now shown, replaces the second
  correction. Both values stay in the history. **0.9.0 to 0.11.0 lose it too, but in row 42
  0.11.0 asked and 0.12.0 does not**: there the record was made offline and answered twice, and
  another device made it too between the two answers. **For a caller**, `read_at` is the commit
  whose record the answer was made over: the rule is in `in_place_of`'s doc comment
  (git-data-store#82), which until now said the commit the panel was showing. That is the
  question's `read_at`, which every replay moves forward, so older values read there can undo a
  later correction. pilot-logbook's "Save it as it is" lost one so, as released (v0.14.1); it is
  fixed on its `main` by Open-Aviation-Solutions/pilot-logbook#585, not released yet.
  git-data-store#80 is for a guard in the store. **Breaking**, with no public item changed, as
  it changes which commits a save makes: 0.11.0 asked about each correction that waited behind
  an answer to the save that made its record. Now one made over that save is carried out in each
  field that the answer left as that save had it, and asked about where the answer changed the
  field too, or where the record was there already when an answer was given, as another device
  may have made it. The rest is as in 0.11.0. **`waiting.json`** is as 0.11.0 writes it, still
  version 3, and opens both ways: a correction that 0.11.0 put in question is tried again at the
  next replay or answer, and carried out where git-data-store#77 allows; and 0.11.0, given a
  file of this one's, asks about such a correction if it has to build it again. **From 0.10.0**,
  all of 0.11.0's entry holds too: a save that would change an earlier answer is asked about, an
  application that asks its own rules again for the question's words is to ask them with no base
  too, and an answer given on 0.10.0 is not known, and does not stand.
- **0.13.0**, breaking (git-data-store#84): each repository that
  `sign_in::github::Api::installations` answers says whether everybody can read it.
  **Breaking**: `Repository` gains the public field `visibility`, so code that builds one, or
  takes one apart without `..`, stops compiling. It is the new `Visibility`: `Private`,
  `Internal` (everybody in the organisation's enterprise can read it), `Public` or `NotSaid`,
  which may be public. A caller that keeps something from the public goes on only with
  `Private`. A stand-in for GitHub is to send `private`, without which a repository is
  `NotSaid`. The list is also refused (`Unreachable`, and the caller asks again) where it
  holds one id twice, or where a page read again differs in anything read of an item, not
  only in its ids. What each answer goes by is in the
  [crate's instructions](crates/git-data-store/INSTRUCTIONS.md). Nothing stored changed, and
  nothing without the `sign-in` feature. None of it was tried against the real GitHub.
- **0.14.0**, breaking (git-data-store#89 and #96; #78 and #92 break nothing). None of it was
  tried against the real GitHub.
  - **A save in question is asked about before it replaces what the person saved since with the
    ordinary form** (git-data-store#89), but in the known cases below. **Breaking**, with no
    public item changed, as it changes which commits a save makes and which saves in question
    are asked about. A save in question, or to be tried, is asked about where it would change
    what an ordinary save (`put`) made since wrote, much as 0.11.0 has it for an answer.
    **A consumer** changes no call for this, but may have a test to change for the next two
    points.
    - **A list changes the other way too**: a save in question that keeps what an answer
      changed in a list (all it put in, in its place, and nothing it took out) is carried out,
      where 0.11.0 to 0.13.0 asked. So is one that keeps what an ordinary save changed in a
      list. Neither where the elements can't be told apart (an `id` there twice, or null).
      Where the save answered had changed the list and the answer left it otherwise, as by
      declining the change, another save must leave it just as the answer did, or is asked
      about, as before (git-data-store#108).
    - **The store's own `Question::why`**, given where the application's comparison with no
      base asks nothing about the record, is "it would replace a newer value in {path}", where
      it was "it would change what an answer given since wrote in {path}".
    - **After the copy is fetched again**, where one of the ordinary saves noted was sent by a
      different commit from the one it arrived as, a save in question is asked about for any
      change (git-data-store#108).
    - **`waiting.json`** keeps its shape and version 3: an ordinary save is noted in
      `answers`, as an answer is, which 0.11.0 to 0.13.0 read, and keep to, but for some of
      several noted together, once one of those is dropped or answered under them.
    - **An ordinary save made under an earlier version** was not noted, and a save in question
      may replace what it wrote unasked. One sent before the upgrade stays so. One still unsent
      then is noted only where a `replay_apart` under 0.14.0 builds it before anything else
      sends it (`send`, or a `put` or an answer with a token), and before any answer.
    - **Known, and left.** A save in question may be carried out, and the person not asked:
      - after the copy is lost and fetched again, where it makes a change that they declined in
        an answer before that (git-data-store#110);
      - where another device, or a replay, takes their change to a list out between two of
        their ordinary saves: an earlier save in question may replace what they last chose for
        the list (git-data-store#111);
      - where they put a change back with their next save, before either was sent: if the first
        is put in question, it may make the change again when it is carried out
        (git-data-store#111).

      And a save in question may be asked about though it replaces nothing, where their answer
      kept their own change to a list, another device had added to that list, and the save
      changes it further, keeping both (git-data-store#111). An answer that holds an older
      value, read at the commit now shown, still replaces a later correction unasked
      (git-data-store#80).
  - **Two facts a host's page needs** (git-data-store#96), for the package of
    [ADR 0002](ADRs/0002-the-pages-side-written-once.md). **New**: `Error::kind`, a failure's
    kind as a word (the variant's name in snake case), with `Error::url`, `Error::saves` and
    `Error::failed_save` for what some carry; and `SyncState::asks`, how many saves need the
    person's answer, which `in_question` counts with those to be tried. **Breaking**:
    `SyncState` gains that public field, so code that builds one, or takes one apart without
    `..`, stops compiling; and what it serialises to gains `asks`. `Error` has no new variant,
    so a match of every one compiles as before. Nothing stored changed.
  - **A server's words that repeat git's `Authorization` header** no longer hold the token in
    base64 in an error, and end there; nor do they hold a token cut short, from 12 characters on
    (git-data-store#78). Nothing in the API or stored changed.
  - **`refresh` no longer puts a repository with no commit in the place of a copy that can't be
    read** (git-data-store#92), as one that lost its branch, which lists no files: it is refused,
    and the copy kept, but for a copy that holds no ref of the server's branch either. Nothing
    in the API or stored changed.
- **0.15.0** (git-data-store#59 and #114), breaking only by the letter of the rule above, as what is
  beside the copy on the device changes. No caller stops compiling, `waiting.json` is as 0.14.0 writes
  it, still version 3, and each save makes the commits it did.
  - **A damaged copy that is replaced is kept** (git-data-store#59), whole, in `kept-damaged` beside
    the new one, where it was removed. **New**: `GitStore::take_replaced`, which says after any call
    that may fetch whether it replaced one, with `Replaced`; and `GitStore::keeps_damaged_copy`. An
    application that asks neither still keeps it. **The latest is always kept, and takes the place of
    any kept before it.** What that can lose: something that only the earlier kept copy held; and on a
    failing disk the later copy may hold less than the earlier. The architect decided this in the
    owner's absence, and the owner can change it.
    - **An application should leave `kept-damaged` and `replaced-damaged`, both beside the copy, out
      of its backups**, as in Android's `backup_rules.xml` and `data_extraction_rules.xml`: they take
      up to the room of a whole copy, for months, and Android backs up nothing at all of an app over
      25 MB, so that the saves in `waiting.json` would not be backed up either.
    - **`forget_copy` removes it too**, and now drops the saves waiting only with the copy. Nothing
      else does but the next one kept: `disconnect`, and moving to another repository, leave it, and
      no call removes it alone. An earlier version leaves it where it is, its `forget_copy` too.
  - **Start again only from what the person was warned of** (git-data-store#114). **New**:
    `GitStore::start_again_as_warned`, given the ids of the saves waiting and the commit that were
    shown, which checks that they are still those and starts again under one hold of the copy, with
    `StartedAgain`: `Again`, or `NotAsWarned` with nothing changed. Where the server's ref is lost, or
    there is no copy, it is refused as `Error::Disagreement`: refresh first, and don't call it again
    unasked. Over a copy known to be damaged it is refused as `Error::Damaged`. `start_again` stays as
    it was.
    - **Where the server's ref is lost**, `Waiting::disagreement` now says so whatever else they
      disagree over; it said the other reason first. With nothing waiting, and the server's branch
      having all that is shown, the refresh that finds that ref again now shows what it fetched, where
      it only noted the ref.
    - **The words of `Error::Disagreement`** say to refresh first where starting again would be
      refused.
    - **Known, and left**: three states that a sync doesn't get out of by itself, all older than this
      ([#116](https://github.com/Open-Aviation-Solutions/git-data-store/pull/116)). For one of them, an
      application calls `refresh` before `replay_apart` where a push is in doubt.
  - **The page's package** (`web/`, git-data-store#97 and #98) is at 0.15.0 too, and is not published
    by this release: its first version is by hand
    ([its `INSTRUCTIONS.md`](web/INSTRUCTIONS.md#publishing)).

## Releasing

Bump `version` in the workspace's `Cargo.toml` in a pull request, with
`Cargo.lock`, and, for a new minor version, in `web/` too: `make check` fails
where the two differ in major or minor, so CI refuses that pull request. **Before merging it, run
`make web-browser-test-all` on it**, where `web/`'s version changes: CI leaves out the browser tests for a
release, and the package isn't published where one fails, though the crate is. Merging it is the
crate's release, and then the page's package's, by jobs of its own after the
crate's, once the owner has published the package's first version by hand
([its `INSTRUCTIONS.md`](web/INSTRUCTIONS.md#publishing)). Until then nothing of it
is published, and an application that takes the new crate finds no package to match it.

On each push to `main`, the Release
workflow (`.github/workflows/release.yml`) asks crates.io whether it holds
the crate at that version yet. When it does not, it runs `make check-crate`,
publishes it through trusted publishing (no crates.io token is kept in the
repository), and tags
the commit `v<version>`. Don't push version tags by hand: nothing runs on them.
A run that failed part-way is finished by re-running its failed jobs: the
publishing job asks crates.io again before publishing and skips a version
already there, and the tagging job leaves a tag that already names the commit.
A job over its time limit shows as cancelled, not failed. GitHub doesn't say whether
"Re-run failed jobs" takes that one in, so re-run it by the icon beside its name: the jobs
that wait for it run again too. Don't re-run all the jobs, which leaves a version already
published without its tag.
Where the package's jobs (`ui-`) fail each time, the fault is real: mend it in a
pull request that leaves both versions as they are. The push that merges it
publishes the package, at the version the crate came out with, and nothing of the
crate's.

**The package is published only where it reads just what the crate on crates.io has**, as a
version on npm can't be replaced: `ui-version` compares `web/tests/from-the-crate.json` with
that at the tag of the crate's version in the same commit, and stops where they differ. So
mend a failed package job before merging a change to that file. After such a change, the
package next comes out with the next minor version of both.

Runs go one at a time, in the order of the pushes, and none is dropped. The
crate never waits for the package in its own run, but the next push's run waits
for all the jobs of the last to end: up to an hour, by their time limits.

Only `main` can release. The crate's publishing job runs in the `release` environment,
which GitHub allows only on `main`, and crates.io's trusted publisher accepts
only that environment, so the package's publishing job, which runs in the
environment `npm`, can't publish the crate; `main` changes only through a pull request with CI
passing.

### Setting it up

crates.io offers trusted publishing only for a crate that already exists, so
the first release is a person's, in this order:

1. **Publish the first version by hand**: from `main`, once the store's code
   is here, so that the first version is the real `0.1.0` and not a
   placeholder: `cargo publish -p git-data-store`. Then tag the published commit on `main`
   by hand, since the workflow tags only a version it publishes itself:
   `git tag v0.1.0 <commit> && git push origin v0.1.0` (a lightweight tag, as
   the workflow makes).
2. **Set up GitHub**: create the `release` environment with a deployment rule
   allowing only the branch `main`, and protect `main`: a pull request, the
   `check` status required, admins included.
3. **Register the trusted publisher on crates.io**: the crate's Settings →
   Trusted Publishing, owner `Open-Aviation-Solutions`, repository
   `git-data-store`, workflow `release.yml`, environment `release`.

Until steps 1 and 3 are done, the Release run goes red on each push to `main`:
it sees the version missing from crates.io and tries, and the
trusted-publishing exchange fails, so nothing is published. Until step 2 is
done, GitHub creates the `release` environment with no rule on it.

## Commands

`make help` lists the targets; `make check-crate` (lint with `cargo clippy
--workspace --all-targets -- -D warnings`, format check, licence headers,
tests; the lint and the tests once without the crate's features and once with
them all) is what the Release workflow runs before it publishes the crate, as no code of an npm package is to
run in a job that can publish it. It leaves out what reads `web/` too (that the
package's tests have what the crate spells, and its files' licence headers), so
that no file there can hold up the crate's release. `make check`, which adds the page's package, is
everything, and what CI runs, on a pull request that is not a draft: `make web-check`, then
`make web-browser-test`, which downloads Chromium where there is none and runs the package's browser
tests, but those for a release.
