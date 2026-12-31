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
package asks, but it can't stop a call that has already been made.

| | Answers |
|---|---|
| `called` | What the records are called: `{ yours: "your logbook", many: false }`. With them, the application's own kinds of failure (`kinds`, below), if it has any. |
| `syncState()` | The crate's `sync_state`, unchanged. |
| `waiting()` | The ids of the saves waiting and the commit the records are at, which the person is warned of before Start again; how many need an answer; whether an earlier send may still arrive; whether there is a repository; and whether the copy is known to be damaged. |
| `whichCopy()` | Which copy is here, in a word of the application's own that the package only hands back: another for each logbook, and another each time a copy is put in the place of one. The repository's address with a number kept beside the copy, say, raised by each replacing. It must answer over a damaged copy: where it can't, Refresh is not offered over one. |
| `isShown(read)` | Whether what was just read is of the records on the page, and not of others, as while one logbook is changed for another. Where it isn't, there is no icon. **Once others are shown, call `otherRecords()`** (below). |
| `sync()` | Sync now, and Refresh: fetch, send what waits, show the records again. With no copy, take one. **Never replace a damaged one.** |
| `replaceDamaged(copy)` | The same, putting a new copy in the place of the damaged one that the person was asked about: `copy` is what `whichCopy` answered of it. Where that is no longer the copy here, change nothing and reject with the kind `copy_changed`: that is said, and the person asked again. Compare the two under the lock that the replacing is made under. Called only as the person has just agreed to it, and for that once: remember nothing of it. |
| `startAgain(warned)` | Start again, from the saves and the commit given, which are those the person was shown. Where they are no longer what is there, change nothing and reject with the kind `records_changed`: that is said, and the new warning shown. **The crate's `start_again` doesn't check this**: the application does, by the steps below. |
| `changedElsewhere()` | Whether the records changed on the server, with nothing fetched. Called only by `askElsewhere`. Answered, a warning that the sign-in has ended goes; that the records are not private stays until a sync settles it, so this needn't check that. |
| `toProfile()`, `toAnswers()` | Go to where the person signs in, and to the changes that need an answer. The popover has closed by then. |
| `isSaid(leads, came)` | May be left out. Whether why the icon needs the person is before them already, as in a toast, so that a screen reader isn't told it twice. `leads` is what the reason is of: `damaged` or another state, or `came`, for `came.not_sent` and `came.failed`. `came` is what the last sync came to, with a warning that it didn't settle in the place of its own reason. |

A sync answers why nothing was sent (`not_sent`), and why something can't be read by this version
of the application (`failed`), each null where that is not so. A call that comes to nothing
rejects, with an error whose `failure` is `{ kind, why }`. An error thrown by any of these is
logged, and stops no later sync; but one that never answers holds up every later one.

### `startAgain`, step by step

The crate lets go of its lock between its calls, and another window may save in between. So:

1. Take the application's own lock, which each of its saves and syncs is made under, in every
   window, and hold it until the last step is over.
2. Read `waiting` and the commit the records are at, from the crate, now.
3. Unless they still disagree (`disagreement`), and the saves' ids, in their order, and the commit
   are those of `warned`, change nothing and reject with `records_changed`.
4. Call the crate's `start_again`. Where it refuses, as an earlier send may still arrive, reject
   with its kind, `in_doubt`: Sync now is then offered in its place.
5. Sync, as `sync` does, and answer what that came to.

### Kinds of failure: `called.kinds`

`{ [kind]: { says, needsYou, signIn, reached } }`. For one of the package's own, what is given
takes the place of the package's, and the rest stands: `says` alone only rewords it. **One that is
new has no flag unless it is given here**, and is then only a sync that came to nothing, said once
the button was pressed:

- `needsYou`: only the person can put it right. The icon warns of it whoever asked for the sync,
  until a sync gets through.
- `signIn`: nothing can be synced until they sign in again, as where the sign-in was changed for
  another's. It is said first, with no button, so `heard(null)` is what gives the button back.
- `reached`: it comes only after the server was reached and the records fetched, as that nobody is
  entered to send the changes. A warning of the sign-in, of the place on GitHub or of a damaged
  copy is then over.

Where the server refused the token, answer `token_refused`. The crate says only `not_taken` where
that was met in sending, so then ask it something else with the same token, as `changed_elsewhere`,
and see. `not_taken` settles no warning.

## What the application tells it

The package syncs nothing by itself: only the popover's button does.

- `addTo(toolbar)`: one more toolbar, as of a page just made.
- `look()`: as the page starts, after each save, and as the page is come back to.
- `otherRecords()`: **as soon as the page shows other records**, as one logbook changed for
  another. All that was learnt of the last is forgotten: why a sync failed, that its copy is
  damaged or its sign-in ended, and a press that still waits. Then it reads again, and there is no
  icon until it has. What it was told by `knows` stands, so tell it what is otherwise of these.
- `during(run)`: around each sync of the application's own, so that the icon turns, and says
  what came of it.
- `knows({ busy, unread, notOffered })`: that a save is under way; that the records could not be
  read; that no sync is offered just now, and why, in a sentence.
- `heard(null)`: **after every sign-in, in every open window**, whether or not `heard` was called
  before. A sync that is refused for the sign-in takes the button away too, and this gives it back.
- `heard(failure)`: that the sign-in is known to have ended, with no sync tried.
- `askElsewhere()`: ask whether the records changed elsewhere, and show it. How often is the
  application's to choose.
- `close()` and `isOpen`: of the popover.

## Its version

It shares its major and minor version with the crate it reads the sync state of, and each has
its own patch. Hold the two together in a test of the application's: the package's version is in
`@open-aviation-solutions/git-data-store-ui/package.json`.

[Mozilla Public License 2.0](https://github.com/Open-Aviation-Solutions/git-data-store/blob/main/LICENSE).
