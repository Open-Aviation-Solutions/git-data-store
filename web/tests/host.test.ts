// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What is read of the host, and what the icon makes of it, over the made-up one.

import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";

import { readSync, syncIcon, type Came, type SyncIcon } from "../src/index.ts";
import { MadeUpHost } from "./made-up-host.ts";

// What can't be read is logged, as here on purpose.
beforeEach(() => void mock.method(console, "error", () => {}));

const drawn = async (host: MadeUpHost, came: Came = null): Promise<SyncIcon> =>
  syncIcon({ ...(await readSync(host)), changed: await host.changedElsewhere(), syncing: false, asked: false, busy: false, came }, host.called)!;

test("a change waits, fails to sync out of reach, and is synced", async () => {
  const host = new MadeUpHost();
  assert.equal((await drawn(host)).name, "Synced");
  host.saves = ["1"];
  host.fails = { kind: "unreachable", why: "x" };
  const offline = await drawn(host, await host.sync());
  assert.deepEqual([offline.name, offline.action, offline.outcome], ["1 change not synced yet", "sync", "You are offline, or your notes can’t be synced just now. Check your connection, then try again."]);
  host.fails = null;
  assert.equal((await drawn(host, await host.sync())).name, "Synced");
  host.changed = true;
  assert.equal((await drawn(host)).name, "Changed elsewhere");
});

test("Start again is of what waits as it was read, and refused once that is no longer so", async () => {
  const host = new MadeUpHost();
  [host.saves, host.disagreement] = [["1"], "made up"];
  const { action, warns } = await drawn(host);
  assert.deepEqual([action, warns], ["again", { saves: ["1"], at: "made-up-commit" }]);
  host.saves = ["1", "2"];
  await assert.rejects(host.startAgain(warns!), { failure: { kind: "records_changed", why: "made up" } });
  await host.startAgain((await drawn(host)).warns!);
  assert.equal((await drawn(host)).name, "Synced");
});

test("Start again is not offered while an earlier send may still arrive", async () => {
  const host = new MadeUpHost();
  [host.saves, host.disagreement, host.inDoubt] = [["1"], "made up", true];
  assert.equal((await drawn(host)).action, "sync");
});

test("what waits is of no disagreement where there is none", async () => {
  const host = new MadeUpHost();
  host.saves = ["1"];
  assert.deepEqual(await readSync(host), { sync: await host.syncState(), stopped: null, warns: null, repository: true, refused: false });
});

test("what can’t be read is null, and a connect or disconnect stopped part-way is told from any other reason", async () => {
  const host = new MadeUpHost();
  for (const [kind, stopped] of [["connecting", "connecting"], ["disconnecting", "disconnecting"], ["disk", null]] as const) {
    host.unread = { kind, why: "x" };
    assert.deepEqual(await readSync(host), { sync: null, stopped, warns: null, repository: false, refused: false });
  }
  host.syncState = () => Promise.reject("no error at all");
  assert.equal((await readSync(host)).stopped, null);
  assert.equal((console.error as unknown as { mock: { callCount(): number } }).mock.callCount(), 8);
});
