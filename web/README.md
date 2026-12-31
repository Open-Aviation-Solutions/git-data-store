# @open-aviation-solutions/git-data-store-ui

The page's side of [git-data-store](https://github.com/Open-Aviation-Solutions/git-data-store),
a Rust library that keeps an application's data in a git repository: what a person is shown of
the copy on their device, and of the changes waiting to be synced. It names no application, and
asks the one it is in for what it needs, through a small interface.

So far it holds what the sync icon shows, worked out and worded, and draws nothing:

```ts
import { readSync, syncIcon } from "@open-aviation-solutions/git-data-store-ui";

// `host` is the application's own `SyncHost`: its calls, and what its records are called.
const read = await readSync(host);
const icon = syncIcon({ ...read, syncing: false, asked: false, busy: false, came: null }, host.called);
```

It shares its major and minor version with the crate it reads the sync state of, and each has
its own patch.

[Mozilla Public License 2.0](https://github.com/Open-Aviation-Solutions/git-data-store/blob/main/LICENSE).
