# The git copy on the device

`GitStore` keeps an application's data repository as a bare git copy in a directory: it reads
one commit's files, makes each save a commit, and fetches and pushes over HTTPS. It is plain
Rust: a host wraps it (an app, a local server), and the application's rules run beside it.
It was pilot-logbook's `rust/git`, moved here on pilot-logbook#440; the issues named here as
`pilot-logbook#…` are where what it does was decided.

- `src/lib.rs`: the store. `src/files.rs`: reading one commit's files, the branch's or
  any other here (`files_at`). `src/save.rs`: what a
  save adds to git's storage, and what a server lacks of commits made here. `src/waiting.rs`:
  the file of saves kept here and not yet sent. `src/copies.rs`: where the copy is, the lock,
  and what a kill leaves. `src/repository.rs`: git's storage, through gitoxide. `src/protocol.rs`: what is
  said to the server. `src/pack.rs`: the pack a save is sent in, and one of the copy's own.
  `src/packing.rs`: packing what saves leave loose. `src/sync_state.rs`: the one sync state a
  host shows. `src/driver.rs`: replaying the saves
  waiting apart, and moving the branch once, and putting a save on the tip as it arrives or
  as an answer (ADR 0001). `src/transport.rs`: how that reaches the
  server. `src/sign_in.rs`: signing in, with the feature `sign-in` alone.
- **It only moves bytes.** The changeset (`src/changeset.rs`) and the patterns
  (`src/pattern.rs`) are what an application hands it, and need nothing of git or the network.
  What the files mean, and what a save did, are the application's. Nor does the three-way
  comparison (`src/three_way.rs`), which an application's use case calls on its own records.
- **There are no plain files**: no checkout and no index. Records are read from git's
  storage, so nothing outside the copy can be reached by what the repository holds. To look
  at them: `git -C <root>/copy show main:<path>`.
- **Only ordinary files are stored files.** A link or a submodule is not read or listed. A
  write takes a link's place, and one beneath it is refused.

## One step shows a change

What is read is the commit that the copy's one branch is at: the files here, which are the
server's branch and the saves kept here and not yet sent. Where the server's branch was last
fetched is a second ref, `refs/remotes/origin/<branch>`. A refresh and a save put what they
bring in git's storage, beside what is there, and move the branch last. So one that fails or
is killed, on a full disk too, leaves the files as they were, with nothing to undo. **Keep it
so: nothing but a refresh (`show`, `update`), the end of a save (`save`), the end of a save
put on the tip or an answer (`put_on_tip` and `save_here`, through `show_kept` and
`show_here`), `start_again`, the end of a replay apart (`build`), and
`GitStore::saves` finishing a write its journal names, moves the branch.**
Where both refs move, `refs/remotes/origin/<branch>` is written first and the branch last.
`apply` (`save`) and a fresh copy (`show`) need no journal for it: between the two the server's
has all that is shown and nothing waits, which is a state that needs nothing put right. The
others are journaled ("A write stopped part-way", below).

- A refresh first reads every file of the commit, so that what is shown can be read. It is
  also how a refresh with nothing to fetch finds damage.
- `apply`'s commit is on no branch until it is pushed. One that was not is never shown, and no
  later save takes it along, as each is made on the branch's commit. `put`'s is shown at
  once, and waits until it is sent.
- **A save's objects are synced to the disk before it is pushed**, and an error of any of them
  fails it. gitoxide says when it could not write one, but syncs nothing itself.
- A save that was pushed is answered as kept even if the branch can't be moved then. The copy
  reads as before it, `changed_elsewhere` says so, another save is `MovedOn`, and the next
  refresh shows it. Saves that `send` sent and could not note wait until the next refresh
  finds them on the server, and are not sent again.

## What holds

- **What is shown is the server's, and the saves kept here.** `apply` is a commit and a push,
  and what it did not push is never shown; it is refused while saves wait. `put` is a commit
  here, if the save fits, then a push of every save waiting. Nothing is merged, and nothing is pushed by force:
  a send names where the server's branch was last fetched as where it must still be, and is
  `MovedOn` without asking if the waiting commits are not on that.
- **`MovedOn` only when the branch is known not to be where the copy is.** The server says
  where it is before anything is sent, and the push names that as where the branch must still
  be. It is asked again when it refuses the branch's update.
- **The settings' address is the only one git goes to.** The machine's and the user's git
  configuration is not read, the copy's own says only whose copy it is (a save over one that
  would have git push elsewhere is refused), and a redirect must keep the scheme, host and
  port. A service's own request (the POST) follows no redirect, as git's does not: the push
  may have been sent whole, and a request after it that could not connect would clear its
  doubt (git-data-store#31). An address with a user name or a password in it is refused, as git would write it to
  the disk. So is one with `http://`, but to this machine itself (a local server, as the
  tests'): the token would go in clear.
- **The token is an argument** of each call that needs it: never kept, written, logged or in
  an error (`without_token`, in `error.rs`, takes it out of the server's words: wherever its first
  12 characters are, with as many more as match, so whole or cut short; and git's header, which
  has it in base64, with everything after it, so what a server says after the header is lost.
  The header is known by its beginning, so that one renewed since is taken out too). It is done
  before a refusal's words are cut.
  It is sent as the password with the username `x-access-token` (`transport.rs`), GitHub's
  convention. GitLab ignores the username and Gitea's source takes the password as the token,
  so there is no username setting (read, not tried).
- **One client uses a copy at a time, and it refreshes, reads and saves in one go.** The
  crate relies on this and does not enforce it. A save keeps the commit it was read at
  (`read_at`, below). `put`, its answers and `replay_apart` hand it to the application, which
  compares ([ADR 0001](../../ADRs/0001-saves-read-at-a-commit.md)), or the safety net does.
  0.4.0's `keep`, given a changeset already made, did not, and made a save over what was
  shown, whatever it was read at (pilot-logbook#395): it became internal to the driver in
  0.5.0, as the ADR's Names say. A `Files` from `files_at` is read outside the copy's lock,
  which this covers too.
- **Another repository's copy is not read as the settings'**: `read`, `list` and `version` refuse
  it, as `apply` does. With no copy there are no files. A copy started on the device and a
  repository's are never taken for each other (below).
- **Nothing is removed from the copy's storage.** `start_again` and a replay move refs, a
  refresh fetches beside what is there, packing keeps every loose object, reachable or not,
  and there is no garbage collection. So a commit once here is still read by its id
  (`files_at`) after every ref moved off it, and after packing: one a save made and a replay
  built again, and one the server's branch had and was put back from by force
  (`a_commit_off_every_ref_is_still_read_after_packing`). A save's `read_at` rests on it
  (ADR 0001). **The one exception is a copy fetched again** after damage (`replace`): it
  holds only what the server sent, so a commit only the old copy had (a save made here, or
  one the server has since dropped) is gone from it, and `files_at` answers none for it. The
  damaged copy it took the place of is kept beside it ("A damaged copy is kept", below), and
  nothing reads that one.
  Keep it so: anything that removed objects (a `gc`, a prune, packing that left out what no
  ref reaches) would lose what saves were read at.
- **One process to a directory.** Within it every use of the copy waits for the others
  (`Place::enter`), whichever path it is named by, which is what makes a `.lock` file found
  there one left by a kill, and safe to remove. `changed_elsewhere` does not hold it
  while it asks the server.

## A copy started on the device (git-data-store#3)

Settings with no address (`repo_url: None`) are for a copy with no repository: `start` makes
it, and its commits are its history until a repository is connected. Decided on
git-data-store#3:

- **Nothing waits.** A save `put` that fits is a commit and the branch moved to it
  (`save_here`), the one step that shows, so it needs no journal; its intent and `read_at` are
  not kept, and `waiting.json` is not written. `waiting` answers nothing waiting, and
  `start_again` nothing to try again; but with
  no copy and a repository's `waiting.json` left, `waiting` is refused, as `start` is.
- **`start` makes an empty first commit**, on `main`, and the saves are on it. So the branch of
  a copy started here always has a commit, and one that is missing is always damage: a read or a
  save is then `Damaged`, and no new history starts beside the saves. The copy is made apart
  (`candidate`) and renamed into place, so a kill leaves none or a whole one.
- **Which a copy is, in one place** (`GitStore::copy_here`, public, answering `CopyHere`:
  `None`, `Repository`, `Started` or `Damaged`, spelled `"none"`, `"repository"`,
  `"started"` and `"damaged"` for a host), by what is on the disk, whatever the settings name:
  - **a repository's**: any positive evidence of a repository, read each alone so that damage
    elsewhere hides none: a `remote.origin.url` in its configuration, a ref under
    `refs/remotes/origin/` (a file of its own, or in `packed-refs`), or `waiting.json` beside it.
    What can't be read is taken for none, that alone: `packed-refs` and the loose refs are read
    apart, and an entry that can't be read is skipped (`shows_a_repository`, not
    `holds_a_servers_ref`, which answers a `Result` for `can_be_read`)
    (`a_servers_ref_shows_a_repository_though_the_packed_refs_cant_be_read`);
  - **started here**: `keeps-saves` in it, which `start` always writes, and none of that;
  - **damaged**: anything else. A refresh with an address mends it, as it does any damaged copy;
    a store with no address answers `Damaged`, as there is nothing to fetch it again from.

  Damage to what is there doesn't count: so a copy started here whose `HEAD`
  or configuration is damaged, or that can't be opened, is still one started here and never
  replaced by a refresh (only by a take the caller allows to, below), while a repository's copy whose configuration is lost still has its server's ref,
  or its saves waiting, and is mended. A repository's copy made before saves were kept
  (`made_before_saves_were_kept`) has no `keeps-saves`, so with its configuration lost it is
  damaged, not started here. The layout is the store's own (`copy/` with `keeps-saves`,
  `packing`, `damaged`), with no marker of its own, so that connecting a repository later
  moves nothing. Where the disk won't say whether one of these files is there, the call fails:
  it is not taken to be absent (`try_exists`, never `exists`), so a disk error never has a
  refresh replace a copy started here, nor `start` pass over a `waiting.json`.

  **A host asks `copy_here` to know what is here** (no copy, a repository's, one started
  here, or damaged), and what to open on, and not `holds_repository` with `exists`
  (git-data-store#40): those answer whether a copy can be used, and are false for a
  repository's copy with no commit yet, and for a copy started here whose branch can't be
  read, which `copy_here` answers as a repository's and one started here (a read of it is then
  `Damaged`, above) (`a_copy_that_cant_be_used_is_still_what_it_is`). It waits for the place's lock, as every
  other call does, so it is never read part-way through a `start`, a refresh, a `connect` or a
  `forget_copy`. A copy part-way through a `connect` (its journal written) or a `disconnect`
  (until its last step) is a repository's, by the same rule; the store's calls then answer
  `Error::Connecting` or `Error::Disconnecting`, each with the repository's address as a value
  (`url`), to connect or disconnect again with (below).

  **A host asks `sync_state` for what to show** (git-data-store#50, for pilot-logbook#520),
  and `copy_here` and `waiting` for the detail: one `SyncState`, read under the place's lock
  in one go, so that it never mixes a copy from before a call with what waits after it. It
  names the first state that holds, in this order (`SyncStateKind`): `damaged`, `none` and
  `on_this_device` (`copy_here`'s `Damaged`, `None` and `Started`, whatever the settings
  name), then, for a repository's copy, `disagreement` (with `why`), `in_doubt`,
  `in_question` (a save in question, or to be tried), `waiting` (saves that are commits here)
  and `synced`. Beside it, whichever it is: `waiting` and `in_question`, the counts of each;
  `asks`, how many of those `in_question` need the person's answer (git-data-store#96), which
  can be given only once the state allows it (not under a disagreement, nor with no copy), and
  which leaves out a save to be tried that can't be replayed: a host learns of that only from
  `Error::ReplayFailed`; and `fetched` and `backed_up`, `Waiting`'s, null where there are none. A copy that is
  damaged or started here has no `waiting.json` (with one it would be a repository's), so
  nothing waits there and its branch is not read for it; with no copy or a repository's,
  what waits is `waiting`'s, **refusals included**: with no copy it is `none` where nothing
  of a repository's is kept, with the settings' repository's saves counted where they are,
  and an error where `none` would hide saves that would be lost (a repository's with no
  address in the settings, another repository's, or a file of them that can't be read)
  (`with_no_copy_it_is_none_unless_saves_kept_would_be_hidden`). **A repository's copy that
  can't be read is `damaged` too** (`can_be_read`: its branch at no commit, or `HEAD` on one
  not there, while it holds a ref of a server's branch, or at a commit whose files can't be
  read, with a server's ref or none), never `synced`; but after a disagreement, which
  `waiting` says where saves wait over it, so that what is at stake leads. One fetched from a
  repository with no commit yet can be read: a branch at no commit with no server's ref is the
  only copy read so without a commit (`Files::reading` tells a usable copy, one at no commit
  and a damaged one apart) (`a_repositorys_copy_that_cant_be_read_is_damaged`,
  `a_damaged_commit_with_no_servers_ref_is_damaged`). **Known, and left**: a copy with
  commits, no server's ref, and `HEAD` on a branch that is not there reads as that fetch, and
  is `synced`, as only the server's ref tells the two apart; once saves are kept, a server's
  ref that is gone is a disagreement already. A disk that won't say is the
  error (`Error::Disk`), never a state: `can_be_read` answers a `Result`, and tells damage (`false`) from the
  system's failure (the error) as every read of the copy does, by `Error::Damaged` against
  the system's errors (`is_the_systems`); `Files::usable` reads the branch and its commit so,
  and a server's ref that is not there is none, while one the system won't read is the error
  and one kept in what is damaged (`refs/remotes/origin` a file, `packed-refs` a directory)
  can't be read, so `damaged` (`a_copy_the_system_wont_read_is_an_error_and_not_damaged`,
  `damaged_ref_storage_is_damaged`). `waiting` reads the branch
  through `Files::usable` too, so a system's failure there is its error, not the
  disagreement that the copy can't be read; and so is a copy the disk won't say is there
  (`Files` asks `try_exists`) (`a_copy_the_disk_wont_say_is_there_is_an_error`). Not in it, as the store holds none of them between calls: that a send or fetch is
  under way, why the last send failed, and that the server's branch has moved since the last
  fetch. Spelled for a host as `{"state": "disagreement", "why": "…", "waiting": 2,
  "in_question": 0, "asks": 0, "fetched": 1765800000, "backed_up": null}`, `why` beside a disagreement
  alone (`the_answer_is_spelled_for_a_host`).

  **Asked from within another call over the copy**, on that call's thread (a refresh's
  `Progress`, `in_place_of`'s `intent`), it answers an error rather than wait for ever on the
  lock, which is not re-entrant: `Place::enter` notes, per thread, the places held
  (`Place::held_here`) (`asked_from_within_a_refresh_it_is_an_error_and_does_not_wait`). Only
  `copy_here` and `sync_state` check it (`GitStore::not_from_within`), as the calls a host
  draws from; every other call waits on the lock. A callback asks nothing of the store, as `Replay::replay` does not, on
  any thread: one it waits on can't be told. **A copy set aside by a refresh** (`replaced`)
  that `Place::enter` could not put back is an error, not none, so that nothing is started or
  fetched in its place and the old copy is never removed for it
  (`a_copy_set_aside_and_not_put_back_is_an_error_and_not_none`); `tidy` moves nothing where
  the disk won't say whether either is there.
- **Synced when started.** There is no server to fetch a copy started here again from, so
  `start` syncs its first commit, `config`, `HEAD`, `keeps-saves` and directories before it is
  renamed into place, and the store's directory after; so does a `start` that finds one here,
  as the one that made it may have been stopped before that.
- **No server is asked.** `refresh`, `refresh_if`, `refresh_if_replacing_started`, `apply`,
  `send` and `changed_elsewhere` answer `Error::NoRepository` before anything else. `Unreachable` is for a copy with an
  address alone.
- **Never taken for a repository's, or the other way round.** A refresh with an address over a
  copy started here is refused (`not_started_here`): it would put the repository's copy in its
  place, and the history would be lost. Connecting a repository is `connect` (below), not a
  refresh, and disconnecting it is `disconnect`. Putting a repository's copy in its place, the
  history lost, is `refresh_if_replacing_started` (below), and only that. A store with no address reads no repository's copy, and `start` is refused over one,
  or where a repository's `waiting.json` is kept with no copy.

### Connecting it to a repository (`connect`, git-data-store#38)

The store's part of pilot-logbook#408 and pilot-training#43. `connect(token, on_progress)` is called on a
store whose settings name the repository, over a copy started here. Nothing is fetched into
the copy. It says `Sending commits: 0 of {total}` through `on_progress` (a `Progress`, as
a refresh's: called while the copy is held, so it asks nothing of the store) as the push starts,
then `Sending commits: {sent} of {total}` after each part (below), the last `{total} of {total}`,
and nothing when there is nothing to send. **The server is asked for its refs first**, and it goes on by what they say:

- **no branch at all** (an empty repository): the whole history is sent, `start`'s empty first
  commit included, and `main` is made there at the copy's tip. The push names a base of all
  zeros (`protocol::push` with no base), which the server takes only while it has no `main`;
  and where the refs the push is given show another branch, made since they were first asked,
  it is `HasOtherHistory`, with nothing sent.
- **`main` at a commit of the copy's history** (a connect cut short after its push, or a copy
  connected again with nothing saved elsewhere meanwhile): what comes after that commit is
  sent, or nothing where it is the tip.
- **anything else** (`main` at a commit the copy's history lacks, or only another branch):
  `Error::HasOtherHistory`, a kind of its own, with nothing sent and nothing changed here. What
  to offer then is the application's (pilot-logbook#408).

**A branch made or moved on the server while the push is under way** (the push's `MovedOn`,
from its own refs or from asking them again after a refusal) has the refs asked again: with
`main` at the tip (an earlier push of this copy's, landing late) it is connected; at a commit
the copy's history lacks, or with only another branch, it is `HasOtherHistory`; and anything
else is still `MovedOn`, for connecting again
(`a_branch_made_on_the_server_during_a_connect_is_the_copys_or_another_history`).

**Before anything is asked or sent**, the copy's configuration is checked as `set_address`
will write it (`Repository::with_address`): one that can't be read, already names an
address, or has git take the settings' address for another (`url.*.insteadOf`, which would
leave the copy not the repository's, or `pushInsteadOf`) is refused, with nothing sent or
changed
(`a_copy_whose_configuration_would_not_make_it_the_repositorys_is_refused_before_anything_is_sent`).

**The history is sent a part at a time** (git-data-store#42): `PART` commits (a hundred) to a
push, the one place the number is set, each push making the branch or moving it on from where
the last left it, so that a long history fits in a phone's memory. Each part is a connect of its
own by the cases above: the first is made where there is no branch, and the rest move it on
from the part before. So a connect stopped between parts, by a kill or the network, is taken up
from the server's branch by the next, which sends only the rest
(`a_connect_killed_between_parts_sends_only_the_rest_when_connected_again`); and a branch moved
by another between parts is the push's `MovedOn`, with the refs asked again, and
`HasOtherHistory` (`a_branch_moved_by_another_between_parts_is_another_history`). The tests set
a part of two commits (`testing::in_parts_of`), so that a short history is several parts
(`a_history_of_several_parts_is_sent_in_as_many_pushes`).

`save::sent_with` makes each part's pack, as for a send: given every commit from the first, it
is the whole of the history to there, as an object a commit takes the place of is then in the
pack too, and is never sent as how another differs from it; a later part's first commit is on
one the server has, so an object may be sent as how it differs from one there. Each object of
a part goes once, however many files or commits hold it. **A part's pack is held in memory**, as
a send's is, and only one at a time: every directory and file each of its commits changed,
whole and not compressed, and beside each the one it took the place of. A directory of 2,000
records named by 36-character ids is about 140 KB, so a part of 100 saves made over a logbook
of 2,000 records holds about 14 MB at once, however long the history (worked out, not measured
on a phone), where sending a history of 1,000 such saves whole would hold about 140 MB; a send
of a few saves holds well under 1 MB. It is written to the server as it is made, so the
request is not held besides.

**Until the last part's push is known to be taken, the copy is one started here**, and
`copy_here` says so: a push refused, cut off part-way, or in doubt, of any part, changes
nothing here, and connecting again asks the refs and ends in one of the cases above (a push
that landed is the second, with what comes after it to send, or nothing). **Once it is taken, the copy is made the repository's**, as a clone would
have left it, in a journaled write (`Writer::Connect`):

1. `waiting.json`, with nothing waiting, `fetched` and `backed_up` now, and the journal. **This
   is the step that shows**: from it on, the copy is a repository's (`copy_here`), and before
   it, one started here.
2. `remote.origin.url` in the copy's `config`, replaced whole and synced (written as
   `config.lock`, which `Place::enter` clears up after a kill).
3. `refs/remotes/origin/main` at the tip, as `saves` finishes any journal.
4. `waiting.json` again, without the journal.

Stopped after step 1, the next use with the address finishes it: `finish_connecting` writes the
address where the copy's configuration has none and the journal is `connect` (from `own_files`
and `is_of_repository`, the two places that ask whose copy it is), and `saves` moves the ref.
So a kill leaves a copy started here or the repository's whole, never one read as damaged, and
the history is sent once (`a_connect_killed_at_each_step_is_connected_by_the_next_with_the_history_sent_once`,
`a_push_cut_off_part_way_is_connected_by_the_next_whether_it_was_taken_or_not`). Until
`connect` answers, the application keeps the copy as one started here (settings with no
address, which read it); a store with the address refuses to read a copy still started here.
**An application that started a `connect` that has not answered calls `connect` again first,
before any read or save**, as a kill once the journal is written leaves a copy that is the
repository's, which a store with no address reads none of (git-data-store#3). Such a store
answers **`Error::Connecting`** for it where the journal is still there, with the
repository's address as a value (`url`), the shape `Error::Disconnecting` has, so that the
application connects again with it (git-data-store#40,
`a_connect_stopped_after_its_journal_answers_the_address_to_connect_again_with`), from a read,
a save or `start`, and changes nothing; it does not finish the connect
itself, as the copy would then be a repository's all the same, and a save kept over it by a
store with no address would wait nowhere. A kill after the last step, before `connect`
answered, leaves no journal: the copy is the repository's, and a store with no address
refuses it as any repository's, which is why the application connects again first rather than
going by the error. Over a copy that is the settings' repository's already, `connect` is done
already. A save after it waits and is sent as any other. **The token is written nowhere**,
and git goes only to the settings' address, as for every call.

A `waiting.json` with a `connect` journal can't be read by 0.6 (it does not know the write),
which then refuses it rather than write over it; it is there only between a kill and the next
use.

### Disconnecting it (`disconnect`, git-data-store#39)

The store's part of pilot-logbook#408's answer of 16 December 2026: a person can disconnect
the repository and keep the records on the device, as if it had never been connected.
`disconnect()` is called on a store whose settings name the repository, over its copy, and
needs no token: nothing is fetched or sent. The records and their history stay, and **the
saves waiting that are commits stay as history**: they are on the branch already, and are
simply no longer waiting. The copy is then one started here, as `start` would have left it
with that history: no `remote.origin.url`, no ref under `refs/remotes/origin/` (a file of its
own, or in `packed-refs`), no `waiting.json`, and `keeps-saves` in it (written where a copy
made before saves were kept lacks it). It is read and saved to through a store with no
address, and `connect` connects it again: the server's branch is then at a commit of the
copy's history, and what was saved since, the saves that waited among it, is sent.

**Refused, with nothing changed, each refusal a kind of `Error` of its own**
(git-data-store#54), so that an application words each by its kind and never by the
store's words (`what_a_disconnect_would_lose_is_refused_and_nothing_changes`):

- while a save waiting has no commit, in question or to be tried: it is not in the history,
  and would be lost. **`Error::SavesNotInHistory`** names how many (`saves`), so that the
  application has the person answer or drop them first, or replays them; a save whose
  commit is not here (after a `replace`) is **`Error::CommitNotHere`**, until a refresh says
  whether the server has it;
- under a disagreement (**`Error::Disagreement`**, where the server's branch was last
  fetched not being known among them, as `saves` makes that one), and while a push is in
  doubt (**`Error::InDoubt`**), as `start_again`'s and the replay's refusals for each are:
  the person settles those first;
- while the copy's history is not on where the server's branch was last fetched
  (**`Error::NotOnServersBranch`**): saves waiting on what it has moved past (they would be
  sent nowhere once disconnected, and `connect` would then find the server's branch outside
  the copy's history), or, with nothing waiting, the branch behind it (a save `apply` pushed
  and could not show, which disconnecting would lose). The person refreshes, and replays any
  saves waiting, first. Moving the branch is left to a refresh, as nothing else but the
  writes "One step shows a change" lists moves it;
- over another repository's copy (**`Error::OtherRepository`**), a damaged one or one a
  save found damaged (`Error::Damaged`: refresh first), and with no copy
  (**`Error::NoCopy`**). With no address in the settings it is `NoRepository`; over a copy
  started here it is done already.

**Told ahead, with nothing changed: `may_disconnect`** (git-data-store#54) answers the error
`disconnect` would answer, or none where it would disconnect the copy, finish one stopped
part-way, or find it done already. It takes the place's lock, and runs the very checks
`disconnect` makes, in `to_disconnect`, which answers what `disconnect` is to do and writes
nothing; `disconnect` then writes the journal (`begin_disconnecting`). So the two cannot
come to differ, and an application refuses before it asks the person wherever it can know,
the `damaged` note, a history off the server's branch and a save whose commit is not here
included, which nothing else a host reads says
(`a_copy_that_may_be_disconnected_is_told_so`). Only what the disk does when the journal is
written can't be told ahead (`a_disconnect_the_disk_wont_write_is_the_disks_error`). It is
an error asked from within another call over the copy, as `copy_here` is.

A journal a write stopped part-way left is finished first, as by every call: so **a
`connect` stopped once its journal was written is finished, then disconnected**, rather than
refused, as connecting again first would come to the same
(`a_copy_whose_connect_was_stopped_is_connected_then_disconnected`).

**A journaled write** (`Writer::Disconnect`), the reverse of a connect's, ordered so that
until its last step the copy still reads as the repository's (any one piece of evidence is
enough for `copy_here`):

1. `waiting.json`, with no saves and the journal (`disconnect: journal written`);
2. the refs of the server's branches removed, from `packed-refs` first, then their own files
   (`disconnect: server's refs removed`);
3. the address removed from the copy's `config`, replaced whole and synced
   (`disconnect: address removed`);
4. `waiting.json` removed, and the store's directory synced. **This is the step that shows.**

**Only `disconnect` finishes it**: while the journal is there, every other call is refused,
with a store with the address or none, as **`Error::Disconnecting`**, a kind of its own,
with the repository's address as a value (`url`) and a why that says to disconnect again
(`not_disconnecting`, from `saves`, `own_files`, `is_ours`, a refresh, `connect`, and
`a_repositorys` for a store with no address). So **an application that started a
`disconnect` that has not answered calls `disconnect` again first, before anything else**, with
the address still in its settings, as for a `connect`. A kill after the last step leaves a
copy started here, and `disconnect` again is done already
(`a_disconnect_killed_at_each_step_is_finished_by_disconnecting_again`). A refresh is refused
too, as it would put the repository's copy in place of one whose saves are no longer noted.
A `waiting.json` with a `disconnect` journal can't be read by 0.6, as with a `connect`'s.

### Taking a repository's in its place (`refresh_if_replacing_started`, git-data-store#49)

The store's part of pilot-logbook#512 (the owner's answer of 21 December 2026, and what the
store would need, on pilot-logbook#408): a person who started on the device, and then connects
to a repository that already holds a history of its own (`HasOtherHistory`), may choose to use
the repository's on this device instead. Before, the application removed the copy started
here (`forget_copy`) and then took the repository's, so a fetch that failed left nothing.

`refresh_if_replacing_started(token, accept, on_progress)` is `refresh_if`, given the same
arguments, that **the caller allows to replace a copy started here**. Over any other copy, or
none, it is `refresh_if`. It is a call of its own, not a flag on `refresh_if`, so that no
caller passes over a copy started here by a `false` set the wrong way, and `refresh_if` stays
as it was. **A copy started here is never replaced unless the caller asks for it**:
`refresh` and `refresh_if` still refuse it (`not_started_here`).

Over a copy started here, it is called on a store whose settings name the repository: the
store has no settings of its own on the disk, so the host takes the repository's address
into its settings in the same step, and reads the copy through a store with it from then on.

- It skips `not_started_here`'s refusal, but still asks what is here first: a copy set aside
  by a refresh and not put back, or a disk that won't say, stops it as it stops `refresh_if`,
  before anything is fetched, so the copy set aside is never removed for the one fetched
  (`a_copy_set_aside_and_not_put_back_stops_a_take_over_one_started_here`). The copy is fetched
  apart (`clone_apart`), as another repository's is: a copy started here has no address, so it
  is never the settings' repository's to be brought up to date in place.
- `accept` is given the files fetched. **Only once it takes them** is the copy replaced
  (`replace`). A refusal (its error is the one answered), a repository with no commit, or a
  fetch that fails drops what was fetched (`drop_apart`), and **leaves the copy started here
  exactly as it was**, its saves and history with it, with nothing sent
  (`a_copy_started_here_is_replaced_only_when_allowed_and_accepted`).
- `replace` reads the record of saves waiting with the settings' address. A copy started here
  keeps no `waiting.json` (one beside it would make it a repository's), so it starts from none
  waiting: nothing of the copy started here waits or is sent, and `fetched` and `backed_up`
  are when it was fetched. Its history goes with it, as the person chose.
- The copy is put in place as any copy fetched again is (`Place::replace`: set aside, renamed
  into place, then removed; or kept, where the one started here is damaged), with nothing to journal, as nothing waits. A kill before it is in
  place leaves the copy started here (`Place::enter` puts one set aside back); after, the
  repository's with nothing waiting, `waiting.json` written or not
  (`a_take_over_a_copy_started_here_killed_once_it_is_replaced_leaves_the_repositorys`).

## Damage, and an app killed during a write

`Place::enter` clears up first: a copy set aside with none in its place is put back, one
that was replaced is removed, or kept where it was set aside as damaged, one that was being
fetched is removed, and so are git's `.lock` files.

Damage is met by fetching the repository again beside the copy and putting it in its place,
which `refresh` does when git fails at what is here (`Error::Damaged`), and not at something
of the system's, such as a full disk, which is **`Error::Disk`** wherever it is met, never
`Other` (git-data-store#54): `error.rs` tells them by the kind of the `io::Error`
gitoxide hands on. A pack that it can't open it passes over, and then finds its objects
missing: `Repository::missing` opens each, so that the system's reason is the one given.
**Known, and left**: where the system won't open the index of a pack holding the commit
shown, a read is `Error::Disk`, but `apply`, and any call through `GitStore::saves`, answers
`Error::Disagreement`: the commit is then not found, `reached` passes over a commit that is
not here, and the server's branch is read as not reaching the tip. Where only the pack's data
can't be opened, the index has the commit, and each is `Error::Disk`. The disagreement was
`Other` before 0.9.0 (git-data-store#54, `a_pack_the_system_will_not_open_is_not_damage`).
Telling it apart in `saves` was tried in #56 and taken out after two reviews each found a case
it got wrong. A repository with no commit never takes the place of files that are here, nor of
a copy that can't be read (`can_be_read`): one that lost its branch lists no files, but may be
the last that holds them (git-data-store#92); but for a copy that holds no ref of the server's
branch either. Everything read is
checked against its id (`Repository::read`), as gitoxide does not do so itself. A save that
meets damage leaves a note in the copy (`damaged`), as a refresh may not come upon it: the
history behind the last commit. Until then what could be read still can.

Only a save's objects, a pack of the copy's own, the two refs, the file of saves waiting, a
copy started here and the address `connect` writes and `disconnect` removes, with the refs
it removes (above), are synced to the disk. What else a power cut damages is fetched again. A copy that is
replaced takes the commits of the saves waiting in it along: those the server has are then
sent, and the others are to be tried (`replace`). **A commit waiting here made on one
that is not here is damage** (`GitStore::saves`), as with a pack whose index is gone: a save
whose own commit is not here is told by that commit alone.

The two limits recorded on pilot-logbook#120 on 2026-12-14 for pilot-logbook#398's store do
not hold for this one (pilot-logbook#412): `damage_to_any_file_of_the_copy_is_mended_with_the_saves_kept` removes, empties,
cuts in half and flips a bit of each file of a copy with two saves waiting, one in a pack of
its own and one loose. No read hangs, none is taken for the system's fault, and refreshing
mends each, with each save sent, or replayed and sent, once. A cut-off object is read to
its end and refused by gitoxide (`loose/find.rs`, and a pack's own checks), not read for ever.

### A damaged copy is kept (git-data-store#59)

**A damaged copy that is replaced is never destroyed**, by the owner's decision of 22 December
2026: it is renamed into `kept-damaged`, beside the copy, byte for byte, but for objects that a fetch had
added to its storage before it met the damage. It holds nothing that it didn't as the copy, so no token.
Nothing reads it, and nothing here gets anything out of it. **One is kept at a time, and that is always
the latest**, which takes the place of any kept before it ([decided 31 December
2026](https://github.com/Open-Aviation-Solutions/git-data-store/issues/59), by the architect in the
owner's absence). What that can lose: something that only the earlier kept copy held; and on a failing
disk the later copy may hold less than the earlier.

| What replaces a copy (`GitStore::replace`, `Place::replace`) | Keeps the old one |
|---|---|
| `refresh`, `refresh_if`, `refresh_if_replacing_started` and the refresh in each round of `replay_apart`, where the fetch into the copy met damage (`update`) | Always |
| The same, over a copy they don't fetch into: noted as damaged, unreadable, of no known repository, another repository's, or started here (`refresh_if_replacing_started` alone) | Unless it `is_whole` |
| `start` | There is none to replace |

Nothing else replaces one: `start_again`, `connect`, `disconnect`, `put`, `apply` and `send` move
refs or files of the copy in place. **`is_whole` takes what it can't tell for damage**: another
repository's copy is whole only where `waiting.json` names the address that it does, as an address cut
short reads as another's; and only where its branch is where the server's was last fetched, or behind
(`shows_what_was_fetched`), as it may be all that holds a commit that no save waiting names. The history
behind the last commit is not read for damage.

- **The caller is told by `GitStore::take_replaced`**, once, by the `GitStore` that the call was made
  through: `Replaced { kept }`. It is no part of what a call answers, as no answer of theirs can gain it
  without breaking its callers, and a `replay_apart` that failed after it replaced the copy answers only
  an error. `keeps_damaged_copy` says whether one is kept, whoever replaced it, for an app closed before
  it told the person.
- **`kept` is always true** in this version. The field is there so that a later one can answer otherwise and
  break nobody. That an earlier one went is logged, and the caller is told no more of it.
- **The rule is at the top of `copies.rs`.** Change it there first, and `kept_rule_tests.rs` with it, which says
  it a second time and holds the code to it over every short run of calls, with each rename and removal failing,
  the app killed at it, or one directory held for good (some seconds).
- **It goes** then, or with `forget_copy`; never with time, a sync or `disconnect`, which keeps the records here
  too. `forget_copy` removes it before the copy, so that a kill leaves none of it with no copy there to show that
  signing out is to be done again; and it takes the copy though one kept can't be removed, and answers why. `waiting.json` goes only
  with the copy: where one set aside, to be replaced, can't be removed, nothing of the copy is. Stopped
  part-way, it is to be called again: `keeps_damaged_copy` counts what is left of one kept.
- **An application should leave `kept-damaged` and `replaced-damaged` out of its backups.** Together they take
  as much room as the copy, for months, and Android backs up nothing at all of an app over 25 MB: the saves in
  `waiting.json`, which its backup is for, would not be in it either.
- **It is only renamed, so keeping it needs no room**, and no refresh fails for that. A new copy needs its
  own, as before: with none for it, the fetch fails (`Error::Disk`), and the damaged copy stays in place,
  as does one kept earlier. That one is not given up for the room.
- **Stopped anywhere, neither the copy in use nor the one just replaced is lost.** The name that it is set aside
  by says what is to come of it, as nothing is written in it: `replaced-damaged` is to be kept, and `replaced` to
  be removed. With no copy in place either is put back, and with one the next use does what the name says.
- **One kept is in the way of nothing**, though another program holds it so that it can't be moved or removed: each
  goes into `kept-damaged` under a number of its own, the highest is the latest, and each use removes the
  others, once it can. Until then more than one is there. Where `kept-damaged` itself can't be made, listed or
  written into, the latest stays in `replaced-damaged`, and is removed just before the next damaged one is set aside
  there: a refresh is refused only where that fails too, and one that then fails or is killed has lost the earlier.
- **Known, and left**: a copy replaced as another repository's, with damage only in its history, is
  removed; one brought here by an app killed before `waiting.json` was written, and replaced at once by
  another repository's, is kept for nothing; one of which every ref and object is gone reads as an
  empty repository's, and is removed.

**What saves leave loose is packed now and then** (`packing.rs`), so that the copy stays
well under Android's 25 MB for an app's backup (pilot-logbook#120): a save leaves each
directory it changed whole, about 80 KB a record saved at 2,000 records in pilot-logbook's
layout. Once there are `LOOSE` (256, about 30
saves) loose objects, `apply`, `put` and an answer pack them, each directory as how it differs from the
one at its path in the commit before, no more than 50 deep. The pack is written apart
(`packing`, beside the copy), synced, and put in place, the pack before its index, and only
then are the loose objects removed: stopped anywhere, each object is loose, packed or both,
so it needs no journal. One that can't be read is left loose. At 2,000 records the copy was
0.8 MB fetched; after 300 saves, 3.2 MB packed against 24.2 MB not, and after 500, 5.0 MB
against 41.5 MB (sizes of the files; pilot-logbook#412). Packing took about 70 ms of a save, once in 32.

## Saves kept here, and sent later (pilot-logbook#120)

`put` commits here first, if the save fits, then pushes; every failure after the commit
leaves the save waiting, and it is shown. `send` pushes every save waiting in one push, forward only.
`waiting` says what waits, and when the server's branch was last fetched and last held
everything. `put` with no token (the application has none: a sign-in ended, or not renewed
offline) commits here and sends nothing. A save the server has by another commit, as after a
`replace` that followed a push in doubt, is one the application finds there already when it
is replayed (`Nothing`, from `three_way`'s `AlreadyThere`), and is dropped once the push is
taken: 0.4.0's `sent_already` (pilot-logbook#413) went in 0.5.0. A replay (`replay_apart`, below) builds the saves again apart
when the server's branch has moved; `start_again`, the way out of a disagreement, drops the
waiting commits and keeps the saves (but those the server's branch has, as last fetched, which
were sent), to be tried at the next replay or answer. Nothing else moves the branch off
commits the server's branch lacks. A save replayed is authored when it was first saved, and
committed when it is replayed; one with nothing in its way is pushed as it was committed
here. A refresh never drops a save: they stay shown on what they were made on until
sent or started again, but those the server turns out to have already are shown as its.

**What each save asked is kept beside the copy**, in `waiting.json`, as the application's text
(its intent: what was asked, so that it can be replayed), which the store does not read and
each application versions itself, with the commit it was read at (`read_at`): so that they
outlive a copy that is replaced, and go into a phone's backup with it. It is the store's own
file, not the application's records:

```json
{
  "version": 3,
  "repository": "<the settings' address>",
  "fetched": 1765800000,
  "backed_up": 1765800000,
  "saves": [
    { "id": "<the store's own for it, tied to no commit>", "saved": { "seconds": 1765800000, "offset": 36000 },
      "commit": "<its commit here, or null while it is in question or to be tried>",
      "commits": ["<each commit that has carried it, oldest first>"],
      "answered": ["<for an answer, each commit that carried the save it answered>"],
      "read_at": "<the commit it was read at, or null>", "intent": "<the application's intent, as text>",
      "in_question": false,
      "depends_on": "<an earlier save in question that wrote its record, by its id, or null>",
      "not_all_noted": false,
      "answers": [
        { "wrote": ["<each commit that carried the save answered, then the answer's own>"],
          "at": "<the commit the branch was at once it was given>",
          "after": ["<for a save on the branch then, each save after it that put there what the answer settled, by its id>"] }
      ] }
  ],
  "unconfirmed": { "base": "<commit>", "tip": "<commit>" },
  "journal": { "write": "replace", "branch": "<commit>", "origin": "<commit>", "undo": [ ],
               "carried": { "write": "send", "branch": "<commit>", "origin": "<commit>" } }
}
```

Times are in seconds since 1970; `offset` is from UTC, as git keeps it. **A later version reads
an older one by its `version`**, through a migration it adds to `waiting.rs`, and writes its
own; one written by a later version is refused, and never written over. Version 1 (0.1.0 to
0.4.0) is read as version 2 (0.5.0 and 0.5.1) by `from_version_1`, and version 2 as version 3
(from 0.6.0) by `from_version_2`. Version 1 to 2: each save's `act` is its
`intent`, and it has no `read_at`, so what it was read at is not known. None is worked out
from the commit its own was made on (decided on git-data-store#10, answer 2). Version 2 to 3
(git-data-store#29): each save keeps its id, which was its first commit's, and the commits that
have carried it are that one and the one it has now, where it has another, and it has no
`answered`; those a replay made between the two, and those of a save it was kept in place of,
were not noted, and are not worked out, so each is marked `not_all_noted`. **A save's id is the store's own from version 3** (`waiting::new_id`), made when it
is first kept and tied to no commit, so it stays the same when a replay commits the save again
or puts it in question, and after a `replace`; one made by 0.6.0 is 32 hexadecimal digits, so
not taken for a commit's id. Before, it was its first commit's, which a replay, an answer and
a `replace` left behind (git-data-store#27). **`commits` notes every commit that has carried
the save**, oldest first: its first, then each a replay or an answer in another's place made of
it again. **`answered`**, for a save kept in place of one in question (`in_place_of`), notes
the commits that carried that one (its `answered`, then its `commits`), as the answer is a save
with a new id carrying on the one it answers; it is kept apart so that the first of `commits`
is still the save's own. Both stay noted where the commit is no longer on the branch, or no
longer here (after a `replace`). `depends_on` (below) takes the first of `commits`, the save's
own first commit as in 0.5; the hold (below) takes them all, with `answered`, to tell which save
another was read over (git-data-store#29). **`not_all_noted`** says that they may not be all:
the save, or a save it was kept in place of, was kept by version 2. An answer takes it from the
save it answers, so a save in question that carries on one kept before 0.6.0 holds as that one
did. It is false where it is not there. **`answers`**
(git-data-store#69, below) are those given while the save waited, oldest first. The version is
still 3. **A file from 0.10.0 or 0.9.0** has none, and is read with none noted: an answer given
from then on is noted on every save waiting, one that the earlier version held or had put in
question among them, but one given on it is not known, and does not stand. **0.10.0 and 0.9.0
read a file with them**, leave them out when they next write it, and then replace an answer as
they always did. **0.11.0** writes the same file as 0.12.0, and each reads the other's: only what
is asked about over an answer differs (git-data-store#77, below). **0.13.0** writes it as 0.12.0
does: nothing stored changed (git-data-store#84).
**0.14.0** writes the same shape, still version 3, and it and 0.11.0 to 0.13.0 read each other's.
It notes an ordinary save in `answers` too (git-data-store#89), in the shape an answer has, so
0.11.0 to 0.13.0 keep to that one. Those that arrive one after another are one note, their commits
in `wrote`, newest first, so that the file grows by about 56 bytes for each, on each save waiting
with no commit (`saves_that_arrive_are_noted_together_and_dropped_alone`). Those versions take the
whole note out where one of its saves is dropped or answered, so under them the others in it no
longer stand, and a save in question may then replace what they wrote. They note no ordinary save
themselves, so one made under them may still be replaced unasked, under 0.14.0 too, by a save in
question then. One still unsent at the upgrade is noted only where a `replay_apart` under 0.14.0
builds it (`note_later`) before anything else sends it (`send`, or a `put` or an answer with a
token), and before any answer; where a push is in doubt, `replay_apart` sends first, and notes
nothing of what that sent. **0.15.0** writes it as 0.14.0 does. A save is a
commit on the branch, in question (`in_question`, with no commit), or to be tried (no commit,
and not in question: what `start_again` and a `replace` leave, and a save that changed nothing
until its push is taken, or while a save in question it was read over waits).
**A save to be tried is tried at the next answer or replay**, not
at the store's next call of any kind: `put` tries no other save. So after a `replace` or a
`start_again`, an application replays at once (`replay_apart`), as soon as it can, which tries
the saves still to be tried and shows them again (git-data-store#15). Until then they are not
shown, and a `put` made meanwhile is sent ahead of them: a known case, decided on
git-data-store#15 (answer (a)). `in_question` and `depends_on` came in version 2 (git-data-store#12), and are read as false and null where they
are not there. **The saves are in the order they are replayed, which is the order they were
tried**, the tip's: the order they were first saved, but after an answer in another's place,
those on the branch come first, then the answer, then each save tried again after it, in the
order it was tried, whatever it came to (git-data-store#29). So those with commits are in their
commits' order, the next replay tries each save over what it was tried over before, and a save
in question is always before a save it holds, as a save is read over only saves already on the
tip. (Until then a save that fitted after an answer went after every save left in question or
to be tried, so one asked about, or that came to nothing, over it was tried before it at the
next replay, and could be dropped.) A save that arrives held goes last.

**A save is read at a commit** ([ADR 0001](../../ADRs/0001-saves-read-at-a-commit.md)):
`read_at` is the full id of the commit the person was shown when they made it, which an
application asks for beside the files (`commit`, beside `version`, which is for display) and
hands to `put`. To read for a save, an application asks `commit` first, then reads everything
through `files_at` of that commit: that `Files` is fixed to the commit and has public `read` and
`list`, so what was read and the `read_at` sent back can't differ, however the branch moves in
between. A `read_at` newer than what the person saw would make a change from elsewhere look
seen, the silent overwrite the design exists to stop. With none, it is the commit the branch is at when the save is kept. A save replayed
keeps the one it was first kept with, and `start_again`, a refresh and a `replace` keep
it too; it is never worked out again. `files_at` reads the files at a commit, and answers none
where that commit is not here: as nothing is removed from the copy's storage ("What holds",
above), that is only after a `replace`, or for a commit never here. No file, as with a
copy made before saves were kept here, is none waiting. A copy with no
`refs/remotes/origin/<branch>` is taken to be the server's only if it was made before saves
were kept here: no save waits, there is no file, and the copy has no `keeps-saves` in it, which
every copy fetched since has (and one taken up is given). Any other is a disagreement, as the
file and the ref may both have been lost with saves unsent. `journal` is left out when there
is none, `undo` for any but `keep` (a save put, or an answer) and `replace`, and `carried` for any but a `replace` written
over an unfinished journal. `unconfirmed` is left out when there is none: it is the push a send makes, from
the server's `base` to its `tip`, written just before it, and `start_again` is refused while it
is there (pilot-logbook#412); `waiting` says so (`in_doubt`), for the application to tell the
person (pilot-logbook#426). **Which failures leave a doubt** goes by how far the push got
(git-data-store#31, ADR 0001 section 3): `protocol::push` answers an error only for a push
known not to have been taken, one that failed before the pack's request was begun (the
connection, the certificate, the token, or any status to the request for the refs, a 5xx
too), or before that request had a connection of its own (`Exchange::never_connected`: a
connection not made, or a certificate that does not hold), or that the server answered with
401 or 403. A report is read as far as it came, however it ended: `ok` for the branch is
`Taken`, and `ng` is `Refused`. Where it had said neither, a report the server gave up on
part-way (git's `ERR`, or band 3) is `Refused` too, and both are checked against where the
server's branch is; anything else that failed after the request was begun (a redirect among
them) is `Answer::InDoubt`, and a whole report that does not name the branch is `Unsaid`, in
doubt too. A push known not taken puts back the
`unconfirmed` that was there before it, so a doubt an earlier push left stands. A push that git's wait gave up on may still land, but only while the server's
branch is at `base`: the push names it as where the branch must be, and is never forced, so
git refuses it once the branch is anywhere else. So it is cleared by that send's own journal,
by a later send that is taken, and by a refresh, or a fresh copy, that finds the server's
branch anywhere but `base`: at `tip` or past it, the saves were sent, and anywhere else the
push will never land. A refresh that finds it at `base` keeps it, and `start_again` says to
refresh, or send the saves again.

**Another repository's file.** The address is compared as `same_repository` (`waiting.rs`)
does, so `…/log`, `…/log/` and `…/log.git` are one repository, as are addresses differing only
in the case of the scheme and the host; the path's case is kept, as servers differ in it. The
copy's address (`Repository::is_of`) is compared the same way. Another repository's file is
read as none if nothing waits in it, and **refused if anything does**, by every call that reads
it, a refresh too, so that it is never written over: signing out (`forget_copy`) drops it, or
the person names that repository again. The refusal points to naming it again, not to signing
out, which an application should let the person do only once they confirm the saves will be
lost (pilot-logbook#425).

### Replaying them apart (`driver.rs`, git-data-store#12)

`GitStore::replay_apart` is the driver of [ADR 0001](../../ADRs/0001-saves-read-at-a-commit.md),
section 3, with its own `driver::Replay`: the application is given a save's intent, the files at
its `read_at` (none where that commit is not here) and the files at the tip being built, and
answers `Keep`, `Nothing`, `Ask(Question)` or `Failed(why)`. It took the place of 0.3.0's
`GitStore::replay`, its `Replay` and `sent_already` in 0.5.0 (git-data-store#15), and its names
are the crate's.

- **A push in doubt is settled first**, by `send`: taken or `MovedOn`, the replay goes on. One
  still in doubt after the refresh (the server's branch is back where the push would move it
  from) stops it, as rebuilt saves could then be sent twice: but not where none of its commits
  is here (after a `replace`), which no send can settle. The saves are then rebuilt on the
  same commit the push would move the server's branch from, so the server takes one of the
  two at most, and if the old one lands, the next round finds each save there already.
- **A round is two journaled writes** (git-data-store#12's answers): first a refresh's own
  (the saves the server has are sent, and the server's ref moves; the branch does not, while
  saves wait, so what is shown is left alone). Then, from the server's commit,
  each save in order. One whose commit is on what is being built (nothing changed under it)
  stands, and the application is not asked: so with the server where it was and nothing in
  question or to be tried, a round is a push. `Keep` is a commit on the tip, on no ref,
  authored when the save was first saved. `Nothing` is to be tried, and dropped once the push
  is taken (a failure to drop them is logged, the round's questions still answered, and the
  next replay sent drops them): **but not while a save in question that it was read over
  waits** (git-data-store#27, narrowed by #29: `held` in `driver.rs`). Kept, the save in
  question may put there what it would change: a deletion of a record that a save in question
  makes finds nothing there, and, dropped, the record would be back once the person kept that
  save. So it stays to be tried (no commit, not in question, nobody asked), and is tried again
  at the next replay and after every answer in another's place: with the save in question kept
  it deletes the record, and with that one dropped it goes. **Read over** is that its
  `read_at` has, at or behind it, a commit that has carried the save in question: any of its
  `commits` (a replay that committed it again among them) or its `answered` (an answer in its
  place), which the file keeps, so they outlive a `replace` that loses the commits themselves
  (`a_deletion_read_over_a_save_committed_again_by_a_replay_is_held`,
  `a_deletion_behind_a_save_answered_in_its_place_is_held`). One not read over it, about
  another record, made while that one was in question, is dropped as before #27
  (`a_save_that_came_to_nothing_not_read_over_the_save_in_question_is_dropped`). **Where it
  can't be told, it is held**, as losing a save is worse than trying it late: the save has no
  `read_at` (version 1), or that commit is not here (after a `replace`), or the save in
  question's commits were not all noted (`not_all_noted`: it, or a save it answered, was kept
  before 0.6.0) (`a_save_that_came_to_nothing_behind_one_kept_before_0_6_0_is_held`,
  `a_save_that_came_to_nothing_behind_an_answer_to_one_kept_before_0_6_0_is_held`).
  **The cost, known**: a held save is
  tried later over whatever is there then. A record changed meanwhile is asked about, but one
  deleted and made again (here or elsewhere) with the same content at the same path is deleted again
  with no one asked
  (`a_deletion_held_deletes_a_record_made_again_with_the_same_content`). That needs a record
  restored by hand, as records are named by ids made once, and now a save read over the one in
  question too. Nothing in what `Replay` answers changed for it. `Ask`, a changeset the store refuses (`Refused`), or the
  safety net (below), puts the save in question, and **the next is still tried**. A failure
  of the disk or the copy while a commit is made is not a refusal: it stops the replay, and
  what is shown stays as it was. Then **the replay's journaled write**, the only one that
  moves the branch: the saves as they stand, the server's ref, the branch to the tip; then
  the push. So one step still shows the change. Another round on `MovedOn`, up to the
  limit.
- **Every save waiting is tried**, those in question too: a replay is a pure function of the
  intent, `read_at` and what is there, so one in question that fits now is kept. Intents and
  `read_at` are never written.
- **`depends_on`, by path** (git-data-store#12's answers): the application's `Question`
  names the path of the record it is about (`path`), and a save put in question names the
  nearest save in question before it whose first commit (the first of its `commits`: for an
  answer, its own, not the answered save's) wrote or deleted the file at
  that path. Where that commit is not here (after a `replace`), or the question names no
  path, it names none. It is worked out again each time.
- **The safety net** (ADR 0001, section 2; pilot-training#29, answer 8): a `Keep` without
  `compared` that writes or deletes a file changed between its `read_at` and the tip is put in
  question, as a `Clash` naming that path. Where `read_at` can't be read, each such file that
  is there from elsewhere (in the server's commit the saves here are built on) counts as
  changed, so a new record is not (git-data-store#10, answer 3), nor one only a save here
  wrote. `compared` is a `Comparison`, which only `three_way` gives, beside what it
  answers: a use case says the comparison was made by having made it. It covers the whole
  save: with it, no file the changeset writes is looked at, so a use case whose save writes
  several files compares each, or does not pass it.
- **A refusal and a failure are told apart** (`save::commit_or_refused`): a changeset, a
  message or an author the store refuses is a `Refused` question; the disk or the copy failing
  is an error, which stops the replay, and nobody is asked.
- **A replay the application could not make stops the call, and nothing more changes**
  (git-data-store#26): `Replayed::Failed`, with why (the records as they are could not be
  read, or the intent is of a version the application does not read), is no question, as no
  answer of the person's changes it. `try_on` answers it as `Error::ReplayFailed`, with why
  and the id of the save that failed (`save`), before anything is written, as a failure of
  the disk is: the round writes nothing, so no save is kept, dropped, put in question or sent
  by it, those tried before it included, the branch does not move, and the next replay tries
  them all again (`a_replay_that_fails_apart_after_saves_that_fit_changes_nothing`).
  `ReplayedApart` does not carry it: the call answers the error alone. **What it leaves
  written**: the round's refresh, before it, is a write of its own, as above, so what it
  fetched stays noted (when, the server's ref, the saves it found sent), while the saves,
  `backed_up`, the branch and the server are as they were; and **what an earlier round of
  the same call wrote stands** (a round on `MovedOn`): the branch and the saves are as that
  round left them, and the host reads `waiting` after the error, which holds each save in
  question (`a_replay_that_fails_in_a_second_round_leaves_what_the_first_wrote`). The call is
  not made one write. **Known, and left**: while the failure lasts, why the other saves are
  in question is not answered, as the error comes alone and `waiting.json` keeps no question.
  Nothing is lost: the questions come back with the next replay once the failure is gone, and
  an application can ask its own `Replay` again meanwhile.
- **A `Question` is spelled one way for a host** (ADR 0001, sections 4 and 5): `kind` in lower
  case, `why`, `path`, `fields`, `read_at` and `depends_on`, null where there are none. Each
  field is `field` (its keys from the record down, `[]` for the whole), `was`, `yours` and
  `now`, each left out where there is no such field or record, and `"was_unknown": true` in
  place of `was` where its base can't be read.
- **What a host passes on is spelled one way** (ADR 0001, section 5): a `Question` and an
  `InQuestion` (`save` and `question`), what became of a save put on the tip (`Saved`:
  `{"kept": {"save", "commit"}}`, `{"held": {"save"}}`, `"nothing"` or `{"asked": <question>}`), what a drop came
  to (`Dropped`: `{"in_question": [<id>, …], "to_be_tried": [<id>, …]}`), and the saves waiting (`Waiting` and each `WaitingSave`, by their fields' names, null where there are
  none), through serde (`a_save_put_and_the_saves_waiting_are_spelled_one_way_for_a_host`).
  `Put` and `ReplayedApart` are not: their `not_sent` is an `Error`, which a host words by
  its kind.
- **A failure's kind is a word of the store's** (`Error::kind`, git-data-store#96, ADR 0002), so
  that every application, and the page's package, keys its words by one spelling: the variant's
  name in snake case. `no_copy` and `other_repository` come of a disconnect alone: other calls
  that meet the same answer `other` (git-data-store#106). `Error::url`, `Error::saves` and
  `Error::failed_save` answer what some carry. A word once released is changed only as a
  breaking change (`each_failure_has_its_word_and_what_it_carries`).
- **Why a save is in question is not kept**: `ReplayedApart` answers each question of that
  replay, and a later one asks the application again.
- Stopped before its write, what is shown is what was before it; after, the next use finishes
  it, and shows what it built. The tests stop it at each point
  (`a_replay_stopped_at_each_step_leaves_what_was_shown_and_the_next_goes_on`).
- The copy is held while it builds, the application's answers included: that one client uses
  a copy at a time is relied on.

### Putting a save on the tip, and answering (`driver.rs`, git-data-store#13)

Arriving, answering and sending are one operation (ADR 0001, section 3): a save is replayed
over the branch by the same `Replay`, given the files at its `read_at` and at the tip,
with the safety net, `depends_on` by path and a refusal told from a failure as for a replay
apart (above). **None of them fetches**: what they keep is a commit here, sent as far as it can
be, as `send` sends (with no token, or the server out of reach, or `MovedOn`, it waits, shown,
and `not_sent` says why).

- **`put`**: a new save, read at the commit the person was shown (none: the branch's). `Keep`
  is a commit on the branch, kept with its intent and `read_at`. `Ask`
  keeps nothing, and the question is answered then and there (`Saved::Asked`), depending on
  any save in question by path. `Nothing` keeps nothing, **unless the save was read over a
  save in question** (git-data-store#29), as the hold above tells it: it is then kept to be
  tried, with an id of its own and no commit, and answered `Saved::Held` with that id, so that
  it is tried again when that save is answered: kept, it deletes the record that one makes; dropped,
  the held save goes at the next replay (`drop_save`, below)
  (`a_deletion_arriving_over_a_save_in_question_it_was_read_over_is_held`). One read before
  that save was made is `Saved::Nothing`, as before
  (`a_deletion_arriving_read_before_the_save_in_question_is_nothing`). The same for
  `in_place_of`'s new intent, the save it answers not counted; it is not dropped by that answer,
  as a save tried again after it may yet be kept under it, and is tried at the next replay
  (`an_answer_that_comes_to_nothing_over_saves_in_question_is_held`). No other save is tried. With no
  repository in the settings, a save that fits is a commit and no more: nothing waits, so the
  id `Saved::Kept` answers names no save kept anywhere, and only its commit is there.
- **`in_place_of`**: an answer that saves again in the place of a save in question; confirming
  cautions is this too. The application is given the intent it replaces, so that it can keep
  the ids that one made, and answers the new one's. Its `read_at` is the commit whose record
  the answer was made over (the rule is in `in_place_of`'s doc comment). Asked about, nothing
  is written, and the save in question stays as it was.
- **`drop_save`** (`drop_in_question` until 0.6.0): an answer that drops a save in question.
  It also drops a save that is **to be tried** (no commit, not in question), by the id an
  `Error::ReplayFailed` names, so that one the application fails at every time does not hold
  every send and every answer for good (git-data-store#26): the person's choice, offered when
  a send fails on it. A save on the branch (one with a commit) is refused
  (`a_save_on_the_branch_is_refused_by_a_drop`): one that fails is first made to be tried by
  `start_again`, which keeps every save.
- **A drop tries no save** (git-data-store#26, its second review's answers), whichever it
  drops: it removes the save from `waiting.json`, writes the file alone, and fetches, asks and
  sends nothing, so it can't fail on another save, and two saves that both fail are each
  dropped (`two_failing_saves_in_question_are_each_dropped`). It answers `Dropped`: the ids of
  the saves still in question, and no question, as none was asked; and **the ids of the saves
  still to be tried, which the application replays as soon as it can**, as after a
  `start_again` (git-data-store#26, its third review's answers). A save that came to nothing
  and was held behind the one dropped (git-data-store#27, narrowed by #29), or held as it
  arrived (`Saved::Held`), is among them: left untried, it is tried by the next replay over
  whatever is there then, and could undo what the person saved meanwhile at the same path.
  **The drop does not remove it itself, a known item that stands** (git-data-store#26), as
  `waiting.json` can't tell a save that came to nothing from one never tried (after a
  `start_again` or a `replace`), and removing a save never tried loses it. Noting in the file
  which saves came to nothing, and over which tip, so that the drop could remove them, was
  tried for git-data-store#29 (in #34), and taken out of 0.6.0 after three reviews each found
  a place that moves the branch and a save the drop could then lose (#29's answers of 19
  December 2026, on the second review of part 2). The rest are tried at that replay or an
  answer in another's place: until
  then a save that depended on the one dropped is as it was, its `depends_on` naming a save no
  longer waiting, which an application reads as none
  (`a_drop_tries_no_save_and_leaves_the_one_that_depended_on_it_as_it_was`,
  `a_save_to_be_tried_that_fails_is_dropped_by_its_id`,
  `a_deletion_behind_a_save_in_question_dropped_is_answered_to_be_tried_and_goes_at_the_next_replay`,
  `a_deletion_held_as_it_arrived_goes_once_its_save_is_dropped`).
  No save is lost by it.
- **A replay that fails** (`Replayed::Failed`), of a save arriving, of an answer's new save,
  or of any save tried again after an answer in its place, is the call's error (`Error::ReplayFailed`,
  naming the save that failed, or none for a save not kept yet), and nothing is written or
  sent: nothing is kept, and an answer is not made, its save in
  question as it was (`a_replay_that_fails_on_arrival_keeps_nothing_and_answers_the_error`,
  `an_answer_whose_replay_fails_is_not_made`).
- **After an answer in another's place, every save in question, or to be tried, is tried
  again**, in order, on
  the tip: one that fits is kept, and the rest are asked about
  again (`Put::in_question`). They stay in the order they were tried, after those on the
  branch and the answer, whatever each came to, so that the next replay tries each over what
  it was tried over here
  (`a_save_asked_about_after_an_answer_is_tried_after_what_the_answer_kept`). A save on the branch is never rebuilt by an answer. One that
  now changes nothing is dropped once nothing waits to be sent ahead of it (the push taken,
  or none needed), and no save in question it was read over waits, as a replay apart drops one (`drop_nothing`; a failure to drop it is
  logged, the answer still made, and the next replay sent drops it).
- **An answer in another's place stands over the saves waiting when it was given**
  (git-data-store#69, `undoes.rs`): it is the person's last word. It is noted on each of them
  (`note_answer`, `answers`), held or not, and one that would change something it wrote is put in
  question, as a `Clash`, with all it asks, and none of it is made
  (`an_answer_stands_over_a_save_held_before_it_in_each_order_of_events`,
  `an_answer_stands_over_a_later_correction_waiting_on_the_same_clash`). One that changes other
  fields alone, or leaves those as the answer did, is kept
  (`a_held_save_of_another_field_is_carried_out`). **A save made after the answer** has nothing
  noted, so it is never asked about for it (`a_save_made_after_the_answer_is_not_asked_about`).
  - **What the answer wrote** is what its commit changed, with what the commits of the save it
    answers did, as the answer may find that there already and make no commit
    (`an_answer_stands_after_a_correction_made_since_the_held_save`). Its values are those the
    branch had once it was given (`at`). The two are compared field by field, as `three_way`
    compares, but in the stored files, as the store does not see an application's views: a file
    that is not JSON is one value, and so is a list, but that one which still has all that the
    answer put in it, in its place, and nothing that it took out, changes nothing the answer wrote
    (`keeps`; never where an `id` is there twice, or is null,
    `a_list_keeps_what_was_changed_in_it_only_where_that_can_be_told`). Where the
    answer left the list otherwise than the save it answered had it, as where the person took that
    change back, `keeps` is not used, and a save that leaves the list any other way than the answer
    did is asked about (git-data-store#108,
    `a_change_to_a_list_that_an_answer_took_back_is_asked_about`). What an earlier answer or
    save changed in that list is still looked at
    (`a_save_that_keeps_what_an_answer_put_in_a_list_is_asked_about_an_earlier_change`,
    `a_save_in_question_that_keeps_what_was_put_in_a_list_is_carried_out`). A record the answer made is written whole,
    but for the next two.
  - **A deletion is carried out only of a record the save answered had made**, by its first
    commit (git-data-store#29); one of a record that was there before is asked about
    (`a_held_deletion_is_carried_out_only_of_a_record_the_save_answered_made`).
  - **A correction of a record the save answered had made is carried out in each field that the
    answer left as that save had it** (git-data-store#77, decided on pilot-logbook#580), as it is
    the person's own later change to their new record. Where the answer changed a field that the
    correction changes too, it is asked about
    (`a_correction_of_a_record_the_save_answered_made_is_carried_out`), and so is one of a record
    that was there before, or was there already when an answer was given, as another device may
    make one known by its path or by a natural `id` too: the answer is over that one
    (`a_correction_of_a_record_another_device_made_too_is_asked_about`). It is one made over that
    save: its `read_at` is at or past one of the
    commits that carried it. Otherwise it was made of a record there before, deleted since and
    made again, and is asked about
    (`a_correction_not_read_over_the_save_that_made_the_record_is_asked_about`). That is looked
    for no further back than it must be, and a commit that can't be read on the way leaves it
    unknown, so the correction is asked about, and the answer never fails for it
    (`an_answer_is_taken_where_an_old_commit_is_missing`). Of a save
    answered more than once in turn, every answer given since the correction was made is to have
    left the field, and none given before it
    (`a_correction_is_carried_out_past_answers_in_turn_that_left_its_field`). A field left so
    is not one that answer wrote, so an earlier answer that wrote it still stands
    (`an_answer_that_left_a_field_leaves_an_earlier_one_standing`). The deletion's
    rule is not the same one: a deletion is carried out whatever the answer changed, unless the
    application asks.
  - **A save on the branch when the answer was given** was shown to the person, who answered
    over it. It stays before the answer, in the file and as it is built again, so that the answer
    is written over it, and nothing is asked. But put out of that order (it came to nothing, or
    was asked about, while the answer was sent), it would be written after the answer, and is
    asked about. `after` tells the two: while every save it names is still to be tried after this
    one, this one comes first. It names the answer, and the saves on the branch after this one
    that changed what the answer settled, as an answer that finds what it asks there already
    makes no commit
    (`a_save_the_answer_was_given_over_is_asked_about_only_once_it_would_come_after_it`).
  - **Of several answers, the last to write a field stands** (`a_later_answer_stands_over_an_earlier`).
    An answer answered in its turn is noted no more, the new one taking its place; nor is one
    dropped (`an_answer_dropped_no_longer_stands`).
  - **A record is told by its `id`**, a field of its JSON, and by nothing else where both have
    one: moved to another file it is the same, and another at its path is not
    (`an_answer_stands_over_a_record_moved`,
    `a_save_of_another_record_is_carried_out_though_every_file_moved`). A file's name may be shared
    by records in directories of their own, and likeness, as git tells a rename, takes a record
    made from another (a renewal) for it. With no `id`, the file tells: one gone and one made in
    one commit are a deletion and a new record, each compared whole, and a correction of the new
    one is asked about, as it may be the one gone, moved
    (`a_record_the_save_answered_made_is_told_by_its_file_where_it_has_no_id`); and a file that
    has come since the answer, where the answer's has gone, is taken for it. Both ask more than they need
    to, and less only of a deletion (below)
    (`a_change_is_compared_by_field_and_by_record`). So an application whose records move is to
    keep an `id` in them.
  - **It holds over later replays and a restart**, as it is noted in the file. Dropped, or saved
    again in its place, the save asked about is gone, and what is saved in its place is an answer,
    which nothing noted holds back
    (`each_held_save_asked_about_can_be_answered_and_that_ends_it`).
  - **The question** is the application's own, asked of its `Replay` with no base (`was` none),
    as with its real one it fits: so each field that differs is named with `was_unknown`, one that
    others changed since it was read among them. Where it does not answer a `Clash` naming the
    file of a record that would be changed so, the store's own names that file alone
    (`the_store_asks_where_the_application_does_not`). An application that asks its rules again
    for why a save is in question, as after a restart, is to do the same where they would keep it.
  - **A save made in place of one waiting is the person's word on it**, so the store keeps it
    over an earlier answer at once, and does not ask about it for that: whether the store had
    asked, for the answer's sake, or the application, for a reason of its own
    (`a_save_confirmed_in_place_of_one_waiting_is_kept_over_the_answer_at_once`). The
    application's comparison still may: read at the replaced save's own `read_at`, it asks where
    that answer has since changed the same field.
  - **Known, and left.** In each, both values stay in the history.
    - A person's answer gives a field the value it has already, and the save it answers had not
      changed that field. It is not one the answer wrote, so a save waiting may still change it.
      They are not asked.
    - The application asks a person about a save waiting for a reason of its own (a caution, a
      clash of other fields). They are not told that it would also change their earlier answer.
      They still have to confirm it.
    - A person answers over a save on the branch, then drops, or answers in its turn, a save
      written after it (`after` still names that one). Built again, the older save is asked about
      though it needn't be, and the answer may be too.
    - A person corrects a record that has no `id`, so that it moves to another file, and then
      deletes it. Once they answer the correction, the deletion is carried out, and they are not
      asked, as the record counts as one the correction made. Neither application has such records.
    - A person logs a record offline and corrects one field of it twice. The first correction is
      then asked about for a reason of its own (a caution), and answered: the second is asked
      about too, as the save answered was a correction, and did not make the record.
    - A person makes a record offline, corrects it, is asked about the first, and makes the record
      afresh before they answer. They are asked about the correction, though nobody else touched
      the record, as the one made afresh is not told from another device's.
    - A person makes a record offline and deletes it, and another device makes it too. They answer
      the first save as it was: the deletion is carried out, and they are not asked, so the other
      device's record goes with it, as in 0.9.0 to 0.11.0.
    - A person corrects one field of a record offline, then another, and another device changes the
      first field. The send asks about the first correction, and merges and sends the second. An
      answer to the first that holds the older value of the second field, read at the commit now
      shown, replaces it: the second correction is lost and nobody is asked, as in 0.9.0 to 0.11.0,
      but that 0.11.0 asked where the person made the record offline and answered twice, and
      another device made it too between the answers.
      A record's own id does not prevent it. A guard against it is git-data-store#80. An
      application does reach this case: pilot-logbook's "Save it as it is", as released in
      v0.14.1, sends the older save's values again, read at the question's commit
      (its fix: Open-Aviation-Solutions/pilot-logbook#585).
      So `read_at` is the commit whose record the answer was made over (the rule is in
      `in_place_of`'s doc comment).
    - An answer fails (`Error::Damaged`) where the commit of an earlier one that it settles is
      here but damaged, or that commit's parent is missing, as in 0.11.0.
    - After a `replace`, where the answer's commit is not here, what it wrote can't be told, and a
      person is asked about any change by a save it is noted on. Where only the commits of the save
      answered are not here, what those changed is left out, and a correction of a record it made
      is asked about (`a_correction_is_asked_about_where_an_earlier_answer_cant_be_read`).
      So a change the person declined in that answer may then be carried out by another save in
      question, and they are not asked (git-data-store#110).
      Of ordinary saves noted together (below), one commit not here is enough to be asked about
      any change. A save sent by a different commit from the one it arrived as is not here after
      the copy is fetched again (git-data-store#108,
      `a_save_made_before_the_copy_was_fetched_again_stands_over_one_in_question`).
    - A person's answer keeps their own change to a list, and another device added an element to
      that list meanwhile. Another save in question that changes the list further, keeping both,
      is asked about, though it replaces nothing of theirs (git-data-store#111).
- **An older value is asked about before it replaces a newer one** (git-data-store#89,
  ADR 0001 section 3).
  - **An ordinary save stands over the saves in question, or to be tried, when it arrived**: `put`
    notes it in their `answers` (`note_arrival`), as an answer is, and `undoes` asks about them by
    it (`a_save_made_stands_over_one_in_question_before_it`). It is noted on each of them, whatever
    they are of, as a save may ask for more than its own commit had to change
    (`a_save_made_stands_over_all_that_one_in_question_asks`); one of another field or record is
    still carried out (`a_save_made_of_something_else_leaves_one_in_question_as_it_was`).
    - **The rule above for a list that an answer left otherwise than the save it answered had
      it is not applied to ordinary saves noted together.** `keeps` is used for each commit of
      theirs, against the list as the newest of them left it, so a change taken out before the
      newest was made may show nothing to keep (the first known case below).
  - **So does a save made after one that a replay puts in question, and kept by it**
    (`note_later`): both were commits as they arrived, so the first could note nothing then
    (`a_save_kept_stands_over_an_earlier_one_put_in_question_beside_it`). Its `after` names it, so
    that the first still comes before it while it is to be tried again.
  - **Known, and left.** In each, a save in question is carried out and the person is not asked.
    - A person changes a list, and the change is then taken out, by another device or by a replay
      that puts their save of it in question. They then save something else. An earlier save in
      question may then replace what they last chose for the list (git-data-store#111).
    - A person changes a value, in a list or a plain field, and puts it back with their next
      save, before either is sent. The send puts the first in question and keeps the second. The
      second is noted on the first by its newest commit alone, which no longer shows that the
      change was put back. The first may later be carried out (git-data-store#111).
- **One write**: the saves as they stand and the branch to the new tip, journaled as a save
  put on the tip is (`show_kept`, the journal's `keep`), so a kill leaves the answer made, whole, or not at all
  (`an_answer_stopped_at_each_step_leaves_it_whole`). An answer that keeps nothing writes the
  file alone, as a drop does. Dropping the saves that changed nothing, after
  it, is a write of the file alone too.

### A record compared three ways (`three_way.rs`, git-data-store#14)

`three_way(was, asked, now)` is the comparison of ADR 0001's section 2, over JSON values: a
record as it was read when the save was made, as the save asks it to be, and as it is now,
each read by the application with the same function. `asked` and `now` are `None` where
there is no record (a deletion, or one not there). The base is a `Base`, one of three:
`Unknown` (its `read_at` can't be read), `Absent`, or `Present`, so that "can't be read" is
never taken as "wasn't there" (decided on #10, answer 3). It answers a `Compared`, and beside
it the `Comparison` the safety net takes (above):

- **`AlreadyThere`** where `now` is as `asked` (whatever the base); where the merge below
  comes to what is there now (the save changes nothing, or its changes are there already
  beside others'); and for a new record (`Absent`) whose id is there now, whatever it holds.
  So **`Absent` is only for a record whose key the save itself made, once** (a new id). A
  record keyed otherwise (a natural key, a fixed path) may have been made since by someone
  else: the application does not pass `Absent` for it, and decides itself what a record
  found there means.
- **`Unchanged`** where `now` is as `was`, a new record not there included.
- Otherwise, with a record on every side, **field by field**: one the save left as it was
  takes `now`'s; one only the save changed takes the save's; one both changed alike stands;
  one both changed differently clashes. Objects are compared key by key where all three are
  objects; anything else, a list included, is one value (answer 7 on pilot-training#29). With no
  clash, a merged record that differs from `now` is **`Merged`**, which the use case still
  runs through the rules.
- **`Clash`**, with each field (its keys from the record down, none for the record as a
  whole) and its three values. A record and nothing are never merged: a record deleted
  elsewhere, or a deletion of one changed since, clashes as a whole.
- **With the base `Unknown`**, nothing is merged: anything but `AlreadyThere` is a `Clash` of
  every field where `asked` and `now` differ, its base `Unknown`.

It decides nothing about whether a kind of record merges: an application that is strict for
a kind treats `Merged` as a question.

### A write stopped part-way: the journal

The file and the refs can't be written as one. So **each write of more than one step first
writes the file with the saves as it will leave them and a `journal` entry**: which write it
is, the commits the branch and `refs/remotes/origin/<branch>` are to be at, and, for a write that
is undone, the saves as they were. It then moves the refs, and writes the file again without
the entry. Every call first puts right a write its journal names (`GitStore::saves`,
`Record::settle`; `read`, `list` and `version` too, before they read):

| Write | Its steps, after the journal | A stopped one is |
|---|---|---|
| `keep`: `put` and an answer | the branch to the new commit, or the last of those made | finished if the branch is at it, and undone if not: the save was not made, or one to be tried is to be tried still |
| `send` (after the push) | the server's ref to the newest save | finished |
| `start_again` | the branch to the server's ref | finished, before anything is read, replayed or kept on it |
| a refresh (`update`) | the server's ref to what was fetched, then the branch to it, unless saves still wait on what is shown | finished |
| a replay apart (`build`) | the server's ref to where it was fetched, then the branch to the tip built | finished: the commits are synced before the journal is written |
| `connect` (git-data-store#38) | the copy's address, then the server's ref to the tip | finished: the server has the history |
| `disconnect` (git-data-store#39) | the server's refs removed, then the copy's address, then the file | finished, by `disconnect` alone: every other call is refused until then |
| `replace` (while saves wait, or the old copy's journal is unfinished) | the fetched copy into the copy's place | finished if the copy's branch and server's ref are at what was fetched, and undone if not: the file is then as it was, and the journal it `carried` is put right on the old copy, which is still in place |

- `put` and an answer tell a branch that moved and was not synced from one that did not move by reading
  it again: one that moved is a save made, and the failure is only logged.
  Where it can't be read again, they fail and leave the journal, for the next use to
  settle by where the branch is then.
- `send` writes only `unconfirmed` before its push. Stopped before the journal, or with the
  journal not written, the saves still wait: the next send is `MovedOn`, as the server is at
  them, the next refresh finds them there, and until it has, `start_again` is refused, as it
  would hand them back to be sent twice. A `MovedOn` does not clear it: the push may have
  landed, and only a refresh says which.
- A refresh's journal holds what it worked out from what it fetched: the saves the server
  has (`reached`) are sent, those whose commits were not here and it lacks are to be tried,
  and the branch moves to the server's only if none still waits on it. The order matters:
  the other way round, a save replayed and sent, then built on by another device, would be
  on neither ref, and be sent twice.
- `replace` with nothing waiting writes the file only after the copy is in place, for when it
  was fetched. A journal the old copy did not finish is settled first, in what the `replace`
  journal leaves, and carried in it: so it is never finished on the new copy, and is put right
  on the old one if the copy did not move. A replace that fails puts the file back as it was.

**Nothing else is put right.** With no journal, the file and the copy agree where the saves
whose commits are here are those on the branch, one on the other (they are sendable if the
first is on the server's ref, and `MovedOn` if not, as after the server's branch was put back
by force); or, with none, where the server's ref has all that is shown. **Anything else is
said, in `Waiting::disagreement`, and nothing is moved or dropped**: a file brought back from a
backup older than the copy, or none, or a server's ref that is gone from a copy made since
saves were kept here. Then
`put`, its answers, `send` and `apply` are refused, a refresh only notes where the server's branch is
(and shows it, where that was all that was lost, nothing waits, and it has all that is shown), reads
show the branch as it is, and the person decides, through the application
(pilot-logbook#426).
`start_again` is the way out: it drops
what is shown since the server's ref, and hands back the saves the file names, but for those
whose commits the server's ref has: they were sent, and are dropped. The intents of commits no
save names are in no record, so they are not handed back.

**An application calls `start_again_as_warned`** (git-data-store#114), with the ids of the saves and the
commit that it warned the person of. Only the store holds its lock from the reading to the reset, so
only it can tell that no other window saved in between. That they are not those is an answer,
`StartedAgain::NotAsWarned`, and no `Error`: `MovedOn` would be read as "refresh and try again", which is
just what may not be done unasked.

It sees just what `waiting` and `commit` see. This is what it answers, given what those two answer in each
state, and what the application then does. `start_again_tests.rs` goes over every row: keep the two together.

| The state | What `waiting` and `commit` tell of | It answers | The application then |
|---|---|---|---|
| No copy, with saves | they disagree; the saves, and no commit | `Error::Disagreement`: refresh first | refreshes, with nothing to ask: that takes a copy and keeps the saves |
| The copy can't be read: its branch, its commit or that one's files are lost | with saves, they disagree; no commit where the branch is lost, and else the commit, though it can't be read | `Error::Damaged` | asks the person, then refreshes, which replaces the copy and keeps it |
| The branch and the server's ref are both lost, or the repository had no commit when it was fetched, with saves | they disagree; the saves, and no commit | `Error::Damaged` | the same; but a repository still with no commit gives the same again, until it has one |
| Noted as damaged, though it can be read | whatever they do | `Error::Damaged` | the same |
| The server's ref is lost, whatever else they disagree over | they disagree; the saves and the commit | `Error::Disagreement`: refresh first | refreshes, and warns anew if they still disagree |
| The copy doesn't show the saves as they were kept | the same | `Again` | replays them |
| The copy shows commits that no save names | they disagree; no saves, or only ones with no commit here, and the commit | `Again`, with those | replays them, if any |
| Any of the last three, with a push in doubt | they disagree, and are in doubt | `Error::InDoubt` | refreshes, and offers it only once the doubt is settled |
| No disagreement: nothing or a save waits, a push is in doubt, a copy started here; or no saves, and no copy, a repository with no commit yet, or the branch and the server's ref both lost | nothing to warn of | `NotAsWarned` | shows how things are now |
| `waiting` can't be read | its error | the same error | says so, as for `waiting` |

Given anything else than what they answer now, it is `NotAsWarned`, but over a copy that can't be read or is
noted as damaged, and where `waiting` or the commit can't be read. The application shows how things are now,
with a new warning if they disagree. So `None` for the commit never starts it again.

Two of its refusals differ from `start_again`'s:

- **Where the server's ref is lost, or there is no copy**, it is `Error::Disagreement`, not `Other`, and it doesn't refresh by
  itself: the person wasn't warned of what that would bring
  ([decided 31 December 2026](https://github.com/Open-Aviation-Solutions/git-data-store/issues/114), by
  the architect in the owner's absence). A refresh notes a lost ref, and ends that disagreement: there is
  then none, or the one behind it. With nothing waiting, and all that is shown on the server's branch, it
  shows what it fetched too, or the old records would be told of as synced. So that reason is said before any other that holds too, or a page would
  offer Start again where only a refresh helps.
- **Over a copy noted as damaged** it is `Damaged`, where `start_again` goes ahead: the next refresh
  replaces that copy, which the person is asked about first, and keeps it, so it is left whole.

**A copy that can't be read** (a broken `HEAD`, or the commit its branch is at gone: damage,
and not the system failing to read it, which is an error) still has
the saves the file names: `waiting` answers them, with that the copy can't be read as the
disagreement, so that nothing is taken to be backed up and dropped by signing out. A refresh
replaces the copy, and they are then to be tried, or sent.

**A save whose commit is not here at all** (it went with a copy that was replaced, or a backup
of the file is newer than the copy's) waits, committed, for the next refresh, which says whether
the server has it. Until then `waiting` lists it as committed, `send` sends the rest, and
`start_again` leaves it as it is, as it may have been sent.

**Where the disk will not let a journal be finished**, what is answered is as it would leave
it, with a warning, and it is tried again at each use. Until it is finished every write but
`start_again` is refused with the disk's error (`Error::Disk`). Reads are refused only while the branch shows
what `start_again` dropped. `start_again` writes its own journal over it, and works.

The tests stop each write at each point between its steps (`step`, and `testing::stopped_at`),
and then do what the app does when it starts again: a read, then `waiting`.

Journal anything new that writes more than one of them.

## The transport

git's smart HTTP is carried by `reqwest`, with the version and TLS of Tauri's HTTP plugin
(the reasons are in `Cargo.toml`). Traps:

- An error raised while reading a pack passes through gitoxide inside an `io::Error`, and
  `error.rs` finds it there. What turns an error into text on the way loses which it was.
- `reqwest::blocking` panics within tokio, where Tauri runs a command: the transport has a
  network thread of its own.
- What is limited is each wait, not the whole, and a wait is longer while a push may still be
  in buffers. A request given up is cut off, so that the server can't take it for a whole one.
  The one exception is the sign-in's `post_form`, whose answers are at most 64 KB: one wait for all.
- **On iOS the TLS is the system's**, and its errors are told apart by the codes in
  pilot-logbook-tauri#56. That code is tested on those codes as text; it has not run on iOS.

## Signing in (`sign_in.rs`, git-data-store#61)

The feature `sign-in`, off by default: without it nothing of this is built, and it brings no
dependency. It is a port of pilot-logbook's `web/src/device-flow.ts` and `web/src/git/sign-in.ts`,
so until pilot-logbook moves to it a fix to one goes to the other. `src/sign_in/flow.rs` is what
is said to the server (RFC 8628, and RFC 6749's section 6), any server's; `src/sign_in.rs` is what a host calls, and what
is kept.

- **No token or code is shown**: not in an error, a log, a panic or a `Debug`. The server's own
  words are never passed on, as it can repeat what it was sent: an error code is named only if
  it is one of `CODES`, and as it is spelled there. `Token` has no `Display` and a `Debug` that
  shows nothing; a host's keep has no room in its error for why. Every way a request can fail is
  tested with a secret wherever the answer has room for one (`failures_that_repeat_a_secret`),
  with all that is logged listened to: put a new kind of failure there.
- **No redirect is followed**, not even within the server, and `http://` goes to this machine
  alone (`transport.rs`, `checked` and `post_form`). The address the server says to enter the
  code at is held to the same, as a page may open it, and no `Debug` shows it, as it may hold
  the code.
- **A wait is made of steps.** `step` asks the server at most once in its interval, so a page
  can ask in turns; `wait` is steps with pauses. How it ended is noted on the code once
  (`DeviceCode::end`), and every later step answers that. A sign-out ends each wait begun before
  it, asked for or polled for as it may be (`Keeping::sign_outs`, looked at under the lock the
  sign-in is kept under). `DeviceCode::stop` waits for neither the server nor the keep: one that
  comes once the sign-in is being kept is too late, and the step says `SignedIn`.
- **The locks**: a code's `polling`, or `renewing`, then `keeping`, then the code's `ended`.
  `polling` and `renewing` alone are held while the server is asked, and never together;
  `keeping` over each use of the keep, so that a sign-out waits for no server; `ended` for a
  moment, over neither. A token good now is found under `keeping` alone. So a keep must not call
  its `SignIn`, or wait for a thread that does (`Keep`).
- **Where it is kept is the host's** (`Keep`). `Kept` has no spelling here, so that
  pilot-logbook's existing entries are read as they are. A keep that fails to clear, or to save a
  new sign-in, leaves nobody signed in: what it may still hold is not used until it keeps another
  (`Keeping::failed`). That is known in memory alone, so a host whose keep would not clear notes
  it beside the keep, as pilot-logbook does. It counts as failed from before it is asked, so one
  that panics has failed too. That is `NotKept`. Any other failure of the keep is `NotNow`, and
  the sign-in stands: to load, to save renewed tokens, or to note a repository or an account.
- **Only the server ends a sign-in, or the person.** A renewal is refused for good by the codes
  of `RENEWS_NO_MORE` alone, each with what says so beside it; after any other answer
  (`slow_down`, a proxy's own `error`) the sign-in stands. `incorrect_client_credentials` is not
  one of them: GitHub documents it for a wrong client id or secret, so a release with a mistyped
  id would sign everybody out. pilot-logbook's tests have it for a refresh token used already;
  if GitHub does answer so, the host is told `Refused` at each ask, and may have the person sign
  in again, which replaces what is kept. The clock here may be wrong, so it
  ends none: a refresh token past its end is still asked with, a token with nothing to renew it
  is given until its end and not forgotten after it, and one the server refuses is renewed at
  the next ask, whatever its end, once the host says so (`refused`).
- **A refresh token is good once** (GitHub's are), so a new pair that is lost signs the person
  out. `SignIn::good` holds three rules, and each has its tests in `sign_in/renewal_tests.rs`:
  one renewal at a time (`renewing`), what it came to being the answer of all who waited for it;
  what is kept is read again once the server has answered, and decides, so that a sign-out or
  another sign-in made meanwhile stands; and the new tokens are kept before any is handed out.
  Where the keep can't be read or written just then, they are held in memory (`unsettled`), and
  the next use of the keep tries again: every use loads through `SignIn::load`, which keeps them
  first, so that none goes by the spent pair or saves it back. A keep that failed may have the
  new pair in place all the same: that is ours, and is saved again before it is used, as it might
  not outlast a kill. An answer lost on the
  way, or an app killed before it was kept, ends the sign-in at the next renewal: nothing here can prevent that. One `SignIn` to a keep, and one
  process: two processes that renew at once are not kept apart, though the one that is refused
  uses what the other kept.
- **A renewal may end the token before it** (GitHub's does at once), while another caller uses
  it. That is not counted or prevented: that caller's way on is `refused`, and to ask again.
  A host knows to by `Error::TokenRefused`. A save answers a refused token as `NotTaken`, as it
  does a hook, so a save alone can't tell. With no refresh token the same token is given again,
  and a second refusal may be about the repository, or be a sign-in ended at the server: the
  store can't tell, so it ends nothing, and the host offers to sign in again beside what it says
  of the repository.
- **A token is given for the repository it is for** (`token_for`, by the store's
  `same_repository`), and that is asked before anything is renewed. What was found with one
  sign-in's token is not noted on another's (`Changed`): the tokens a sign-in has had here tell
  it from another (`Keeping::tokens`). A repository or an account that can't be noted signs
  nobody out, as no token changed.
- **The time is handed in** (`Clock`), so that no test waits for it. A wait goes by the time
  gone by (`elapsed`), which no change of the device's clock moves; what is kept, and a code's
  `expires_at`, are by the clock (`now`).

### GitHub's part (`sign_in/github.rs`, git-data-store#62)

The one file that knows a server by name: where its sign-in is made (`server`), and what a sign-in
reaches (`Api`), which pilot-logbook's page asks in `web/src/git/github.ts`. Its answers were
checked against GitHub's REST documentation, for the version of the API in `VERSION`.

- **It decides nothing.** It answers the account, and each installation with its repositories:
  none and several are answers, not errors. Which one is wanted, whose name a commit has, and the
  words are the application's.
- **Each repository says whether everybody can read it** (`Visibility`, git-data-store#84), from
  GitHub's `private`, and from its `visibility` only to say less:

  | `private` | `visibility` | Answer |
  |---|---|---|
  | true | absent, null or `private` | `Private` |
  | true | `internal` | `Internal`: everybody in the organisation's enterprise can read it |
  | false | absent, null or `public` | `Public` |
  | anything else that can be read (they contradict each other, a word not known, `private` absent or null) | | `NotSaid` |

  A `private` that is neither true nor false, or a `visibility` that is no text, fails the call, as
  any item that can't be read does. `NotSaid` may be public, and is a case of its own, not an
  `Option`'s none, so that a host has to meet it; the enum is not `#[non_exhaustive]` for the same
  reason. What to do about each is the host's: one that keeps something from the public goes on only
  with `Private`. It is what GitHub said as it was asked, and can be changed there at any time after;
  it is not noted with the sign-in, or kept anywhere, so a host to which it matters asks again.
  GitHub's REST schema for the list has `visibility` as optional: "The repository visibility: public,
  private, or internal." It doesn't say what `private` is for an internal one; the GraphQL
  documentation has `isPrivate` as "private or internal". Neither was tried against GitHub.
- **GitHub's API refuses git's name.** `transport::get` sends `User-Agent: git-data-store`, and
  git's requests and the sign-in's form posts keep `git/2.0 (git-data-store)`. Seen on
  22 December 2026, `GET https://api.github.com/user` with a made-up token
  (git-data-store#74): named `git/2.0 (git-data-store)`, a 403 and a web page (`text/html`);
  named `git-data-store`, a 401 in JSON, "Bad credentials". The tests' API server (`Fake`)
  refuses a GET named as git, or not at all, the same way.
- **It takes a token, and fails with the store's `Error`**, as the store's calls do, so a host
  does the same for either: on `TokenRefused` (a 401 alone here) it calls `SignIn::refused`, takes
  the next token and asks once more. All of a call is asked with the one token, so what it answers
  is one sign-in's, to note with that token (`reaches`, `signed_in_as`).
- **A list is whole or an error**, never a part (`Api::list`). The pages are asked for by number,
  so no address GitHub gives is followed with the token, and each says how many there are in all:
  they must agree, and that many must come, none of them twice (by id). An
  item that can't be read fails the call too. One
  removed and one added between two pages leave the number as it was, so a list of several pages is
  read again but for its last, and each page must have the same items, in any order, with all that is
  read of each (a repository's name, address, `private` and `visibility`) as it was: one made public
  meanwhile is not answered as private. What GitHub says that is not read here, as its stars, doesn't
  count. That costs a list of up to a hundred nothing. Only what changed and changed back meanwhile
  is missed.
- **A list is what GitHub lists, which may lack an organisation that uses single sign-on**, with
  nothing to say so. GitHub's "SAML and GitHub Apps": "When you sign in to an app, a credential
  authorization is created for each organization that you have an SSO session for", and without one
  "you may not see repositories owned by your organization". So the host tells the person to start a
  session (`https://github.com/orgs/ORGANIZATION-NAME/sso`), revoke the App's authorisation and sign
  in again. GitHub documents `X-GitHub-SSO: partial-results` for classic personal tokens, and doesn't
  say whether an App's user token gets it, so it is not looked for.
- **A 403 is not always about the token.** GitHub answers one for asking too often, which is
  `Unreachable`: renewing the token would not help. GitHub documents no exact words for a secondary
  limit, so it is told broadly (`asked_too_often`), and in doubt is a limit. Any other is `Other`,
  with its status, but as one installation's repositories are read.
- **An installation GitHub refuses to list hides no other**: a 403 that is no limit, or a 404, for
  its repositories makes it `unreadable`, if it is GitHub's own (a JSON object with a `message`). One
  that isn't, as a proxy's page or a body cut off, says nothing of the installation, and is
  `Unreachable`. GitHub documents both statuses for that request and not
  what they mean there; as the same token was good for the installations just before, they are taken
  to be about that installation (a list of allowed networks, single sign-on, an App removed since).
  `X-GitHub-SSO` marks only one of the causes, so it is not looked for, and its address is not
  passed on. Any other failure fails the call.
- **A suspended installation is said to be** (`suspended`), and its repositories are not asked for:
  what GitHub answers then is not documented, and a refusal would hide the other installations.

## gitoxide, and what is ours

Its smaller crates are used, and not `gix`, which brings those that start programs
(credential helpers, filters, ssh) and that read the machine's configuration. They are of one
release of gitoxide, and are taken up together: a new one, about each month, has a new minor
version of nearly every crate, and can change what is used here.

gitoxide has no push, so `protocol.rs` and `pack.rs` are ours. The fetch is too, over the same
few functions: its own (`gix-protocol`) brings its transports and `gix-command`. Keep to what
is needed:

- **Version 0 of the protocol**, which every server speaks, and a push has no other than.
- **One round**: a fetch names what it wants and a few commits that are here, and is done.
  Packs are read, checked and indexed by `gix-pack`.
- **One branch, forward only.** Nothing can make a push by force, or of another ref.
- **A save's pack is thin**: a directory that changed is sent as how it differs from the one
  before it, which the server has. The server checks each object against its id, so one that
  were made wrongly would be refused. What is alike at the two ends is left out, and no
  more: a record added sends little, and one renamed sends most of a large directory.

### What to watch for in a release

Each is something the store does itself because gitoxide does not, with the change in
gitoxide that would let it go. The trial is pilot-logbook#401, with its report on
pilot-logbook#403.

| Ours | Where | What would let it go |
|---|---|---|
| **The push**, and **the fetch** | `protocol.rs`, `pack.rs` | A push in gitoxide (it has none). For the fetch, `gix-protocol` without its transports and `gix-command` (the trial found it brings both, and the store wants no program started) |
| **Syncing to the disk** | `Repository::set_ref`, `sync` (`repository.rs`), `save.rs` | gitoxide syncing what it writes (objects, their directories, refs and locks). It syncs nothing now, so a save's objects and the branch are synced here |
| **Checking an object against its id when it is read** | `Repository::read` (`verify_checksum`) | `gix-odb` doing it when it finds an object. The trial found that git reads some damage as something else |
| **A pack that can't be opened** | `Repository::missing` (`repository.rs`) | `gix-odb` failing, and not only logging, when it can't open a pack. The store opens each pack itself when an object is not found, so that the system's reason is the one given |
| **Damage told apart from the system's fault** | `is_the_systems` (`error.rs`) | Errors of gitoxide's that say which it is, and not only an `io::Error`'s kind (some are of the system's without its number). Any change in the kinds of error a read or a write makes needs the tests of damage again (the trial also tried 319 cases by hand, on pilot-logbook#403) |
| **Packing what saves leave loose** | `packing.rs`, `write_own` (`pack.rs`) | A repack in gitoxide (it has no `gc`) that writes a pack of loose objects with deltas, and syncs it. Ours finds what each directory differs from by its path in the commit before, and writes the first of each path in a pack whole |
| **The thin pack** | `difference` and `write` (`pack.rs`) | A pack writer in gitoxide that makes thin packs. Ours leaves out only what is alike at the two ends of a directory: a renamed record sends most of a large directory (the trial: 38 to 55 KB at 2,000 records, against 1 KB for a record added). Comparing entry by entry would send both changes alone |
| **The Rust version** | `rust-version` in `crates/git-data-store/Cargo.toml` (1.95) | gitoxide's `rust-version` is 1.95 now (`gix-odb` 0.88, `gix-pack` 0.78 and the rest). A release that asks for more raises this crate's, and the toolchain in CI, and is breaking for a consumer built with an older one |

Nothing here is a reason to take a release earlier. A new release is a reason to look.

### Looking at a release

- **Where.** Releases are at https://github.com/GitoxideLabs/gitoxide/releases (a tag of the
  program, `vX.Y.Z`, and one of `gix`, with a note of what the crates in it changed). Each
  crate keeps its own `CHANGELOG.md` in its folder of that repository (`gix-odb/CHANGELOG.md`,
  `gix-pack/CHANGELOG.md`, `gix-protocol/CHANGELOG.md`, and the others `Cargo.toml` names),
  and the repository has one of its own at the top.
- **Which version is the newest:** `cargo search gix-odb --limit 1`, and the same for each
  `gix-` crate in `Cargo.toml`. They are of one release, so one is enough to see that there
  is a new one; `cargo info gix-odb` says its `rust-version`.
- **What to read:** the changelogs of the crates the store names, for each row of the table:
  a push, the fetch, syncing, a checked read, a pack that can't be opened, a kind of error, a
  thin pack, and `rust-version`. Also what is breaking in the crates' interfaces, as most
  versions are.
- **What to do with it.** Take the new versions up together, in a pull request of their own,
  with `make check` (the tests of damage and of a full disk are in it). Open an issue for each
  row that can now go, and one for a change that the store needs to follow. A release with
  nothing on the list needs nothing but the pull request.

## Tests

`make test` runs them against `git http-backend` behind a small server
(`src/testing.rs`), so they need `git`; `ring` is built from source, which needs a C
compiler. They are within the crate, so that shorter waits and a certificate of their own
need no way in from outside. The kills are real: a test starts its own program again and
ends it part-way. The full disk is a limit on a file's size, set on such a program alone.
