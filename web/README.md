# @open-aviation-solutions/git-data-store-ui

The page's side of [git-data-store](https://github.com/Open-Aviation-Solutions/git-data-store),
a Rust library that keeps an application's data in a git repository: what a person is shown of
the copy on their device, and of the changes waiting to be synced. It names no application, and
asks the one it is in for what it needs, through a small interface.

So far it holds the sync icon and its popover:

```ts
import { SyncIcons } from "@open-aviation-solutions/git-data-store-ui";
import "@open-aviation-solutions/git-data-store-ui/sync-icons.css";

// `host` is the application's own `SyncHost`, below. The icon is put last in each toolbar.
const icons = new SyncIcons(host, document.querySelectorAll("ion-toolbar"));
await icons.look();
```

## Ionic

It is drawn with [Ionic](https://ionicframework.com)'s elements, which the application brings
(`@ionic/core`, a peer dependency) and defines before it makes the icon: `ion-alert`,
`ion-button`, `ion-buttons`, `ion-icon` and `ion-popover`. It also registers these of
[ionicons](https://ionic.io/ionicons), by these names, with `addIcons`: `alert-circle`,
`cloud-done-outline`, `cloud-download-outline`, `cloud-offline-outline`, `cloud-outline`,
`cloud-upload-outline` and `sync-outline`. The colours are its theme's.

**The application's own stylesheet needs nothing for it**: no `[hidden]` rule, as the package's
hides all that it hides, and none by its classes. It is to load Ionic's `core.css`, as for any of
Ionic's elements, and `sync-icons.css`.

## What the application answers: `SyncHost`

**Before an application takes this package, its `sync` and `startAgain` must leave a damaged copy
as it is, and answer `damaged`.** So must each sync of its own, on a timer or as the page starts.
The crate's `refresh` and `replay_apart` put a new copy in a damaged one's place, and whatever
only this device had goes with the old one, so that is only to be once the person was asked. The
package asks, but it can't stop a call that has already been made. The steps are
[below](#a-damaged-copy-step-by-step).

| | Answers |
|---|---|
| `called` | What the records are called: `{ yours: "your logbook", many: false }`. With them, the application's own kinds of failure (`kinds`, below), if it has any. |
| `syncState()` | The crate's `sync_state`, unchanged. |
| `waiting()` | The ids of the saves waiting and the commit the records are at, which the person is warned of before Start again; how many need an answer; whether an earlier send may still arrive; whether there is a repository; and whether the copy is known to be damaged, as a save or a fetch met it. |
| `whichRecords()` | Which records the page shows now, in a word of the application's own: the repository's address, say. Null while it shows none. What is learnt of records is kept with this word. |
| `whichCopy(records)` | Which copy is here, in a word of the application's own that the package only hands back, **and that is never used twice**: the steps below make one. `records` is the word for those it is asked of; with none given, answer of those that the other calls answer of. It must answer over a damaged copy: where it can't, Refresh is not offered over one. |
| `isShown(read)` | Whether what was just read is of the records on the page, and not of others, as while one logbook is changed for another. Where it isn't, there is no icon. **Once others are shown, call `otherRecords()`** (below). |
| `sync()` | Sync now, and Refresh: fetch, send what waits, show the records again. With no copy, take one. **Never replace a damaged one.** |
| `replaceDamaged(copy)` | The same, but the damaged copy that the person was asked about may be replaced: `copy` is what `whichCopy` answered of it. **Under the lock that the replacing is made under, check that the copy here is still that one, and that it is still damaged or can't be read**, by the steps below. Another copy: change nothing, and reject with the kind `copy_changed`, which is said, and the person asked again. The same one, but whole: only sync, as `sync` does. Called only as the person has just agreed, and for that once: remember nothing of it. |
| `startAgain(warned)` | Start again, from the saves and the commit given, which are those the person was shown. Where they are no longer what is there, change nothing and reject with the kind `records_changed`: that is said, and the new warning shown. **The crate's `start_again` doesn't check this**: the application does, by the steps below. |
| `changedElsewhere()` | Whether the records changed on the server, with nothing fetched: the crate's `changed_elsewhere`. Called only by `askElsewhere`. That they have ends a warning of the sign-in, and no other; that they haven't ends none, as the crate says so without asking of a copy that isn't the repository's. |
| `toProfile()`, `toAnswers()` | Go to where the person signs in, and to the changes that need an answer. The popover has closed by then. |
| `isSaid(leads, came)` | May be left out. Whether why the icon needs the person is before them already, as in a toast, so that a screen reader isn't told it twice. `leads` is what the reason is of: `damaged` or another state, or `came`, for `came.not_sent` and `came.failed`. `came` is what the last sync came to, with a warning that still stands in the place of its own reason. |

A sync answers three things:

- `not_sent`: why nothing was sent, or null;
- `failed`: why something can't be read by this version of the application, or null;
- `fetched`: **whether this very sync fetched the records from the server**, whatever then became
  of the changes. This is what ends a warning of the sign-in, of the place on GitHub, or of a
  damaged copy, so answer true only where the server let it in, the place was found to be as it
  should, and the records here were brought up to date, or a new copy taken. With `not_taken`, or
  with nobody entered to send the changes, it can well be true; offline, or refused, it is false.
  Where you can't tell, answer false: the warning then stays until a sync that can.

A call that comes to nothing rejects, with an error whose `failure` is `{ kind, why }`; a sync that
rejects is taken not to have fetched, so one that did is to answer. An error thrown by any of these
is logged, and stops no later sync; but one that never answers holds up every later one.

### A damaged copy, step by step

Every step is made under one lock of the application's own, which each of its saves and syncs, and
`whichCopy`, takes, in every window.

**The word of a copy.** It is the records' own word with a random id (a UUID) after it: never a
count or a time, which can come round again. Keep the id in a file of its own for each lot of
records, outside the store's directory, and never remove it, not even with the copy. Where there is
none, `whichCopy` makes one, and writes it before it answers. Then, for each call after which
another copy may be here (a take where there was none, the replacing of a damaged one,
`replay_apart`, `connect`, and forgetting the copy):

1. Write a new id: to a file beside, flushed to the disk, then renamed over the old one.
2. Make the call.

Stopped before the first is done, the same copy is here under its old word, and nothing was
changed. Stopped between the two, or part-way through the second, either the old copy is here under
a new word, so that a question still open is refused and asked again; or the new one is, under a word
that nobody was asked about. In no case has a copy a word that another had.

**A copy is known to be damaged, or can't be read**, where `sync_state` says `damaged`, or a
disagreement because the copy can't be read; where `sync_state`, `waiting`, `may_disconnect` or a
read of every file answers the error `damaged`, or `disk`; or where a fetch of the application's own
met it, which it noted with the copy's word. `waiting()` says `damaged` for each that the state
doesn't.

**`sync`**, which replaces nothing:

1. Where the copy is known to be damaged, or can't be read, answer `damaged`, with `fetched` false.
2. With no copy here, write a new id and take one with the crate's `refresh`; so too over the copy
   of a repository that had no commit, which holds nothing. Otherwise bring the copy up to date
   with `refresh_if`, whose `accept` refuses whatever it is given. What was fetched into the copy
   here stands all the same, and a new one that was to take its place is dropped. The answer is
   your own refusal either way. The first is so where `waiting`'s `fetched` has moved; it is in
   seconds, so begin no fetch within the second of the last. Where it has not moved, the fetch met
   damage: note that with the copy's word, and answer as in step 1.
3. Where changes wait, write a new id, and call `replay_apart`. Answer what it came to, with
   `fetched` true, as step 2 did. Where that is `damaged`, note it too, with the word there is now.

**`replaceDamaged(copy)`**:

1. Unless `whichCopy` is still `copy`, change nothing, and reject with `copy_changed`.
2. Unless the copy is still known to be damaged, or can't be read, replace nothing: go on as `sync`
   does, and answer that. A disk that failed for a moment may have recovered while the person was
   asked.
3. Write a new id, and with it the note that a fetch met damage, if there was one, as the same copy
   is here until the next step is done.
4. Call the crate's `refresh`. It too replaces only a copy that it finds damaged, or can't read, and
   leaves it where no new one can be taken: answer why, with `fetched` false.
5. Try what waits over the new copy, as in `sync`'s step 3.

Stopped before step 3 is done, nothing was changed. Stopped between 3 and 4, the damaged copy is
here still, and the person is asked again. Stopped after 4, the new copy is here, and the changes
wait for the next sync.

**What the crate doesn't give yet, so that this can't be promised whole.** `replay_apart` fetches
once more itself, and puts a new copy in the place of one that this second fetch finds damaged,
where the first, a moment before, did not; a download that comes short is taken for damage too.
Then a copy is replaced that nobody was asked about, and all that an application can do is to have
given it a new word. It would take three things of the crate, each under its own lock: a `refresh`
and a `replay_apart` that answer `damaged` and leave the copy; an id that is made with each copy, and
is in it; and a replacing that is given that id, and refuses where the copy is another, or whole.

### `startAgain`, step by step

The crate lets go of its lock between its calls, and another window may save in between. So:

1. Take the application's own lock, which each of its saves and syncs is made under, in every
   window, and hold it until the last step is over.
2. Read `waiting` and the commit the records are at, from the crate, now.
3. Unless they still disagree (`disagreement`), and the saves' ids, in their order, and the commit
   are those of `warned`, change nothing and reject with `records_changed`.
4. Call the crate's `start_again`. Where it refuses, as an earlier send may still arrive, reject
   with its kind, `in_doubt`: Sync now is then offered in its place.
5. Sync, by the steps of `sync` above, and answer what that came to.

### Kinds of failure: `called.kinds`

`{ [kind]: { says, needsYou, signIn } }`. For one of the package's own, what is given
takes the place of the package's, and the rest stands: `says` alone only rewords it. **One that is
new has no flag unless it is given here**, and is then only a sync that came to nothing, said once
the button was pressed:

- `needsYou`: only the person can put it right. The icon warns of it whoever asked for the sync,
  until a sync has fetched.
- `signIn`: nothing can be synced until they sign in again, as where the sign-in was changed for
  another's. It is said first, with no button, so `heard(null)` is what gives the button back.
  There is always a link to Profile, where the person signs in: the word "Profile" in `says` is made
  one, and where there is none, "Go to your Profile." is added.

Where the server refused the token, answer `token_refused`. The crate says only `not_taken` where
that was met in sending, so then ask it something else with the same token, as `changed_elsewhere`,
and see.

## What the application tells it

The package syncs nothing by itself: only the popover's button does.

- `addTo(toolbar)`: one more toolbar, as of a page just made, whether it is on the page yet or not.
- `look()`: as the page starts, after each save, and as the page is come back to.
- `otherRecords()`: **as soon as the page shows other records**, as one logbook changed for
  another, and `whichRecords` answers so. It reads again, and there is no icon until it has. What
  was learnt of the last is kept with them, and said again only once they are shown again. What it
  was told by `knows` stands, so tell it what is otherwise of these.
- `during(run, records)`: around each sync of the application's own, so that the icon turns, and
  says what came of it. `records` is `whichRecords`' word for those that `run` syncs, which need not
  be the ones shown: what it comes to goes with them, whichever of this and `otherRecords()` is
  called first.
- `knows({ busy, unread, notOffered })`: that a save is under way; that the records could not be
  read; that no sync is offered just now, and why, in a sentence.
- `heard(null)`: **after every sign-in, in every open window**, whether or not `heard` was called
  before. A sync that is refused for the sign-in takes the button away too, and this gives it back.
- `heard(failure)`: that the sign-in is known to have ended for the records shown, with no sync
  tried. That a copy is damaged isn't told by this, but by `waiting`.
- `askElsewhere()`: read again, ask whether the records changed elsewhere, and show it. How often
  is the application's to choose.
- `close()` and `isOpen`: of the popover.

### How long a warning stays

Until something shows it to be over, as a warning too long is better than one lost. What was asked of
the server before it came shows nothing of it.

| | Over once |
|---|---|
| The sign-in has ended | `heard(null)`; a sync of this page fetched; or `askElsewhere` found the records changed |
| Not private, or another kind that `needsYou` | A sync of this page fetched |
| A sync found the copy damaged | Another copy is here (`whichCopy`); or a sync of this page fetched |
| Something can't be read by this version | A sync of this page fetched, and nothing was kept back |
| Why the last sync failed | The next sync; or nothing waits, and another window has synced since |
| Changed elsewhere | The records are fetched, by any window |

So where another window syncs, this one may warn until it syncs too, or is told.

## Its version

It shares its major and minor version with the crate it reads the sync state of, and each has
its own patch. Hold the two together in a test of the application's: the package's version is in
`@open-aviation-solutions/git-data-store-ui/package.json`.

[Mozilla Public License 2.0](https://github.com/Open-Aviation-Solutions/git-data-store/blob/main/LICENSE).
