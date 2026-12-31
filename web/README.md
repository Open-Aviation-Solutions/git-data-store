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

## What the application answers: `SyncHost`

**Before an application takes this package, its `sync` and `startAgain` must leave a damaged copy
as it is, and answer `damaged`.** So must each sync of its own, on a timer or as the page starts.
The crate's `refresh` and `replay_apart` put a new copy in a damaged one's place, and whatever
only this device had goes with the old one, so that is only to be once the person was asked. The
package asks, but it can't stop a call that has already been made.

| | Answers |
|---|---|
| `called` | What the records are called: `{ yours: "your logbook", many: false }`. With them, the words of the application's own kinds of failure (`kinds`), if it has any. |
| `syncState()` | The crate's `sync_state`, unchanged. |
| `waiting()` | The ids of the saves waiting and the commit the records are at, which the person is warned of before Start again; how many need an answer; whether an earlier send may still arrive; whether there is a repository; and whether the copy is known to be damaged. |
| `isShown(read)` | Whether what was just read is of the records on the page, and not of others, as while one logbook is changed for another. Where it isn't, there is no icon. |
| `sync()` | Sync now, and Refresh: fetch, send what waits, show the records again. With no copy, take one. **Never replace a damaged one.** |
| `replaceDamaged()` | The same, putting a new copy in the damaged one's place. Called only as the person has just agreed to it, and for that once: remember nothing of it. |
| `startAgain(warned)` | Start again, from the saves and the commit given, which are those the person was shown. Where they are no longer what is there, change nothing and reject with the kind `records_changed`: that is said, and the new warning shown. **The crate's `start_again` doesn't check this**: the application does, in the same go. |
| `changedElsewhere()` | Whether the records changed on the server, with nothing fetched. Called only by `askElsewhere`. |
| `toProfile()`, `toAnswers()` | Go to where the person signs in, and to the changes that need an answer. The popover has closed by then. |
| `isSaid(leads, came)` | May be left out. Whether why the icon needs the person is before them already, as in a toast, so that a screen reader isn't told it twice. |

A sync answers why nothing was sent (`not_sent`), and why something can't be read by this version
of the application (`failed`), each null where that is not so. A call that comes to nothing
rejects, with an error whose `failure` is `{ kind, why }`.

## What the application tells it

The package syncs nothing by itself: only the popover's button does.

- `addTo(toolbar)`: one more toolbar, as of a page just made.
- `look()`: as the page starts, after each save, and as the page is come back to.
- `during(run)`: around each sync of the application's own, so that the icon turns, and says
  what came of it.
- `knows({ busy, unread, notOffered })`: that a save is under way; that the records could not be
  read; that no sync is offered just now, and why, in a sentence.
- `heard(failure)`: that the sign-in is known to have ended, with no sync tried. The icon then
  has no button, so tell it `heard(null)` once somebody has signed in.
- `askElsewhere()`: ask whether the records changed elsewhere, and show it. How often is the
  application's to choose.
- `close()` and `isOpen`: of the popover.

## Its version

It shares its major and minor version with the crate it reads the sync state of, and each has
its own patch. Hold the two together in a test of the application's: the package's version is in
`@open-aviation-solutions/git-data-store-ui/package.json`.

[Mozilla Public License 2.0](https://github.com/Open-Aviation-Solutions/git-data-store/blob/main/LICENSE).
