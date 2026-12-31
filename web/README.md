# @open-aviation-solutions/git-data-store-ui

The page's side of [git-data-store](https://github.com/Open-Aviation-Solutions/git-data-store),
a Rust library that keeps an application's data in a git repository: what a person is shown of
the copy on their device, and of the changes waiting to be synced. It names no application, and
asks the one it is in for what it needs, through a small interface.

So far it holds what the sync icon shows, worked out and worded, and draws nothing:

```ts
import { readSync, syncIcon, type SyncRead } from "@open-aviation-solutions/git-data-store-ui";

// `host` is the application's own `SyncHost`: its calls, and what its records are called.
let read: SyncRead | null = null;
let changed: boolean | null = null; // not known yet
const draw = async () => {
  read = await readSync(host, read);
  return syncIcon({ ...read, changed, syncing: false, asked: false, busy: false, came: null }, host.called);
};
let icon = await draw();
// It asks the server, so the icon is drawn without waiting for it, and again once it answers.
changed = await host.changedElsewhere().catch(() => null);
icon = await draw();
```

Where `icon.replaces` is set, its button puts a new copy in the place of a damaged one: ask what
it says first, and do nothing unless the person agrees.

It shares its major and minor version with the crate it reads the sync state of, and each has
its own patch. Hold the two together in a test of the application's: the package's version is in
`@open-aviation-solutions/git-data-store-ui/package.json`.

[Mozilla Public License 2.0](https://github.com/Open-Aviation-Solutions/git-data-store/blob/main/LICENSE).
