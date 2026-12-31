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

**No application is to take this package before
[#59](https://github.com/Open-Aviation-Solutions/git-data-store/issues/59) is in a release of the
crate, and its syncs answer `replaced` from it.** Where only a sync's own fetch comes upon damage,
the crate puts a new copy in the old one's place in that same fetch, with nobody asked. Up to 0.14.0 it
removes the old one, with whatever only that held. With #59 the damaged copy is kept, and with
`replaced` (below) the person is told afterwards that it was replaced, and is kept.

**Nor before its `sync` and `startAgain` leave a copy that is known to be damaged, or whose state
can't be read, as it is, and answer why.** So must each sync of its own, on a timer or as the page
starts. The crate's `refresh` and `replay_apart` would replace that one too, which is only to be once
the person was asked. The package asks, but it can't stop a call that has already been made. The steps are
[below](#sync-replacedamaged-and-startagain-step-by-step).

| | Answers |
|---|---|
| `called` | What the records are called: `{ yours: "your logbook", many: false }`. With them, the application's own kinds of failure (`kinds`, below), if it has any. |
| `syncState()` | The crate's `sync_state`, unchanged. |
| `waiting()` | The ids of the saves waiting and the commit the records are at, which the person is warned of before Start again; how many need an answer; whether an earlier send may still arrive; whether there is a repository; and whether the copy is known to be damaged, as a save or an earlier sync met it. **The commit is null where the crate can't give it**, as with no copy or a branch that is lost, and the rest is answered all the same: reject only where the crate's `waiting` fails. |
| `whichRecords()` | Which records the page shows now, in a word of the application's own: the repository's address, say. Null while it shows none. What is learnt of records is kept with this word. |
| `isShown(read)` | Whether what was just read is of the records on the page, and not of others, as while one logbook is changed for another. Where it isn't, there is no icon. **Once others are shown, call `otherRecords()`** (below). |
| `sync()` | Sync now, and Refresh: fetch, send what waits, show the records again. With no copy, take one. **Never replace one that is known to be damaged.** |
| `replaceDamaged()` | The same, but the damaged copy may be replaced. Called only as the person has just agreed, and for that once: remember nothing of it. It may be called over a copy that is no longer damaged, which is then only synced. |
| `startAgain(warned)` | Start again, from the saves and the commit given, which are those the person was shown. Where they are no longer what is there, change nothing and reject with the kind `records_changed`: that is said, and the new warning shown. The crate's `start_again_as_warned` checks this, by the steps below; its `start_again` doesn't. |
| `changedElsewhere()` | Whether the records changed on the server, with nothing fetched: the crate's `changed_elsewhere`. Called only by `askElsewhere`. That they have ends a warning of the sign-in, and no other; that they haven't ends none, as the crate says so without asking of a copy that isn't the repository's. |
| `toProfile()`, `toAnswers()` | Go to where the person signs in, and to the changes that need an answer. The popover has closed by then. |
| `isSaid(leads, came)` | May be left out. Whether why the icon needs the person is before them already, as in a toast, so that a screen reader isn't told it twice. `leads` is what the reason is of: `damaged` or another state, or `came`, for `came.not_sent` and `came.failed`. `came` is what the last sync came to, with a warning that still stands in the place of its own reason. |

A sync answers four things, of which the last may be left out:

- `not_sent`: why nothing was sent, or null;
- `failed`: why something can't be read by this version of the application, or null;
- `fetched`: **whether this very sync fetched the records from the server**, whatever then became
  of the changes. This is what ends a warning of the sign-in, of the place on GitHub, or of a
  damaged copy, so answer true only where the server let it in, the place was found to be as it
  should, and the records here were brought up to date, or a new copy taken. With `not_taken`, or
  with nobody entered to send the changes, it can well be true; offline, or refused, it is false.
  Where you can't tell, answer false: the warning then stays until a sync that can.
- `replaced`: **that this very sync put a new copy in a damaged one's place**, as `{ kept }`, or null. It
  is the crate's `take_replaced`, unchanged. The person is told, whether or not they asked for the
  sync; left out, they are not.

A call that comes to nothing rejects, with an error whose `failure` is `{ kind, why }`; a sync that
rejects is taken not to have fetched, so one that did is to answer, as is one that `replaced`. An
error thrown by any of these is logged, and stops no later sync; but one that never answers holds up every later one.

### `sync`, `replaceDamaged` and `startAgain`, step by step

All the steps of one are made under one lock of the application's own, which each of its saves and
syncs takes, in every window: the crate lets go of its lock between its calls.

**A copy is known to be damaged** where:

- the crate's `sync_state` says `damaged`, or a `disagreement` whose `why` begins "the copy here
  can't be read"; or it fails, with `damaged` or `disk`;
- `may_disconnect` fails with `damaged`, as the crate notes in the copy the damage that a save or a
  sync met; or a read of every file does, where the application makes one. `waiting()` says this one
  as `damaged`. No other failure of these two is damage, `disk` included.

**`sync`**:

1. Where `sync_state` fails, for whatever reason, replace nothing, and answer that failure. Where the
   copy is known to be damaged otherwise, answer `damaged`. `fetched` is false for both.
2. Call the crate's `refresh`, which takes a copy where there is none. Where it fails, answer why,
   with `fetched` false.
3. Where changes wait, call `replay_apart`. Answer what it came to, with `fetched` true.

Whatever 2 and 3 came to, a failure too, then ask `take_replaced` of the crate's `GitStore` that they were
called through, and answer that as `replaced`. It answers once, and each `GitStore` for its own calls:
where a sync makes more than one, ask each, and answer the last that isn't null.

**Whatever else may fetch, as a save that refreshes first, or the taking of a copy**, may replace a damaged
copy too, so ask `take_replaced` after each such call of the crate's, whatever it answered, before its
`GitStore` is dropped. It is handed on by making the whole of it, the save too, through `during` (below), as
a sync that answers `replaced`; or, where what it came to isn't null, once it is over, by
`during(async () => sent, records)`, with what it came to in `sent`. `look()` tells nothing of it. A copy
known to be damaged is left as it is here too, by `sync`'s step 1.

**`replaceDamaged()`**: where the copy is still known to be damaged, go on from `sync`'s step 2.
Otherwise do as `sync` does, from its step 1: another window may have replaced the copy meanwhile.
`refresh` puts a new copy in the damaged one's place, and keeps that one, but in two cases:

- where no new one can be taken, it fails, and leaves the damaged one;
- where the damage is only in a file of a change waiting, it doesn't meet it. The send in step 3 does,
  which notes it and comes to `damaged`: the person is asked again, and that Refresh replaces it.

**`startAgain(warned)`**:

1. Do as `sync`'s step 1.
2. Call the crate's `start_again_as_warned`, new in the release that has #59, with the ids and the
   commit of `warned`. It checks that they are still those, and that the changes and the copy still
   disagree, and starts again, under one hold of its lock. Where it answers `NotAsWarned`, reject with
   `records_changed`; where it fails, reject with that. Neither fetched, nor changed anything, but that where
   it fails with `disk` it may have started again all the same: the next read then shows it.
3. Go on from `sync`'s step 2.

It is refused with `in_doubt`, as an earlier send may still arrive, and with `disagreement` where the crate
has lost where the server's branch was, or there is no copy here. **Don't refresh and call it again**: that would start again from what
the person wasn't warned of. The icon offers Sync now for the first two, and Refresh with no copy. It offers
Start again only once a sync has settled the doubt, or found the server's branch, and they still disagree.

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
- `look()`: as the page starts, after each save, as the page is come back to, and once the copy was
  removed from the device (the crate's `forget_copy`), which ends what was said of it, though
  `whichRecords` answers null by then.
- `otherRecords()`: **as soon as the page shows other records**, as one logbook changed for
  another, and `whichRecords` answers so. It reads again, and there is no icon until it has. What
  was learnt of the last is kept with them, and said again only once they are shown again. What it
  was told by `knows` stands, so tell it what is otherwise of these.
- `during(run, records)`: around each sync of the application's own, so that the icon turns, and
  says what came of it. **And around each taking of a copy, and each connect**, which answers `fetched`
  true once it is made: else what was learnt of the copy before it is said of the new one. `records` is `whichRecords`' word for those that `run` syncs, which need not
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
| A sync found the copy damaged | A sync of this page fetched |
| Something can't be read by this version | A sync of this page fetched, and nothing was kept back |
| Why the last sync failed | The next sync; or nothing waits, and another window has synced since |
| Changed elsewhere | The records are fetched, by any window |
| A damaged copy was replaced | The popover that said so has closed, and a sync of this page has fetched since; or another is replaced; or there is read to be no copy here |

The last is no warning, and is kept no longer than the page is open: an application that wants to say it
later can ask the crate's `keeps_damaged_copy`. It is said in the window that synced alone.

So where another window syncs, or replaces a damaged copy, this one may warn until it syncs too, or
is told. A Refresh agreed to over a copy that is whole by then only syncs.

## Its version

It shares its major and minor version with the crate it reads the sync state of, and each has
its own patch. Hold the two together in a test of the application's: the package's version is in
`@open-aviation-solutions/git-data-store-ui/package.json`.

[Mozilla Public License 2.0](https://github.com/Open-Aviation-Solutions/git-data-store/blob/main/LICENSE).
