// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What is read of the host, and what the icon makes of it, over the made-up one.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { beforeEach, mock, test } from "node:test";

import { readSync, syncIcon, type Came, type SyncIcon, type SyncRead, type SyncState } from "../src/index.ts";
import { MadeUpHost } from "./made-up-host.ts";

// What can't be read is logged, as here on purpose.
beforeEach(() => void mock.method(console, "error", () => {}));

const drawn = async (host: MadeUpHost, came: Came = null): Promise<SyncIcon> =>
  syncIcon({ ...(await readSync(host)), ofOthers: false, changed: await host.changedElsewhere(), syncing: false, asked: false, busy: false, came }, host.called)!;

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
  assert.deepEqual(await readSync(host), { sync: await host.syncState(), before: null, stopped: null, asks: 0, warns: null, repository: true, refused: false, damaged: false, copy: "made-up-copy" });
});

const NOT_KNOWN = { sync: null, before: null, stopped: null, asks: null, warns: null, repository: null, refused: null, damaged: null, copy: "made-up-copy" };

test("what can’t be read is null, and a connect or disconnect stopped part-way is told from any other reason, as is a copy that can’t be read", async () => {
  const host = new MadeUpHost();
  for (const [kind, known] of [["connecting", { stopped: "connecting" }], ["disconnecting", { stopped: "disconnecting" }], ["other", {}], ["disk", { damaged: true }], ["damaged", { damaged: true }]] as const) {
    host.unread = { kind, why: "x" };
    assert.deepEqual(await readSync(host), { ...NOT_KNOWN, ...known });
  }
  host.waiting = () => Promise.reject("no error at all");
  host.syncState = () => Promise.reject("no error at all");
  assert.deepEqual(await readSync(host), NOT_KNOWN);
  // Nor by a host that throws at once, or can't say which copy is here.
  for (const call of ["waiting", "syncState", "whichCopy"] as const) host[call] = () => { throw new Error("made up"); };
  assert.deepEqual(await readSync(host), { ...NOT_KNOWN, copy: null });
  assert.equal((console.error as unknown as { mock: { callCount(): number } }).mock.callCount(), 15);
});

const rejects = () => Promise.reject(new Error("made up"));

test("what waits not being read is not that nothing does, nor that there is no repository", async () => {
  const host = new MadeUpHost();
  host.waiting = rejects;
  const { repository, refused, damaged } = await readSync(host);
  assert.deepEqual([repository, refused, damaged], [null, null, null]);
  host.syncState = async () => ({ state: "damaged", waiting: 0, in_question: 0, asks: 0, fetched: null, backed_up: null });
  const it = await drawn(host);
  assert.deepEqual([it.action, !!it.replaces, it.says], ["refresh", true, ["The copy of your notes on this device is damaged. If your notes are on GitHub, Refresh can take a new one from there in its place."]]);
});

test("the changes that need an answer are as the host reads them now, with the state or without, and as last read only where neither can be", async () => {
  const host = new MadeUpHost();
  host.saves = host.asked = ["1"];
  const { syncState, waiting } = host;
  const first = await readSync(host);
  host.syncState = rejects;
  const named = async (read: SyncRead) => syncIcon({ ...read, ofOthers: false, changed: null, syncing: false, asked: false, busy: false, came: null }, host.called)!.name;
  assert.equal(await named(await readSync(host)), "Sync needs you. 1 change to settle");
  host.saves = host.asked = [];
  const answered = await readSync(host, first);
  assert.deepEqual([answered.before, answered.asks, await named(answered)], [first.sync, 0, "Sync can’t be checked"]);
  host.waiting = rejects;
  const neither = await readSync(host, answered);
  assert.deepEqual([neither.before, neither.asks, await named(neither)], [first.sync, null, "Sync needs you. 1 change to settle"]);
  Object.assign(host, { syncState, waiting });
  assert.equal((await readSync(host, neither)).before, null);
});

test("a damaged copy met by a sync is left, and only Refresh, asked about, is then offered, after that is forgotten too", async () => {
  const host = new MadeUpHost();
  host.damaged = true;
  for (const came of [await host.sync(), null, "unanswered"] as Came[]) {
    const it = await drawn(host, came);
    assert.deepEqual([it.action, !!it.replaces, it.needsYou], ["refresh", true, true]);
  }
});

/** What the crate does over a damaged copy, and what can be known of it beforehand, by the crate's own test (`page_tests.rs`). */
type Damage = { damage: string; state: SyncState["state"] | null; unread: string | null; waiting_unread: string | null; saves: number; commit_read: boolean; may_disconnect: string | null; replaced_by: string[] };
const crate = JSON.parse(readFileSync(new URL("from-the-crate.json", import.meta.url), "utf8")) as { over_a_damaged_copy: Damage[] };

test("no button would have the crate replace a damaged copy unasked, but where only a fetch comes upon the damage", async () => {
  const unasked: string[] = [];
  for (const { damage, state, unread, waiting_unread, saves, commit_read, may_disconnect, replaced_by } of crate.over_a_damaged_copy) {
    // What replaces it is what a Refresh, a Sync now or a Start again comes to, or what a host accepts, and nothing else it calls.
    assert.deepEqual(replaced_by.filter((call) => !["refresh", "refresh_if", "refresh_if_replacing_started", "replay_apart"].includes(call)), []);
    assert.ok(replaced_by.includes("refresh"), damage);
    const host = new MadeUpHost();
    const failed = (kind: string) => Promise.reject(Object.assign(new Error("made up"), { failure: { kind, why: "made up" } }));
    host.syncState = () => (unread === null ? Promise.resolve({ state: state!, why: "made up", waiting: saves, in_question: 0, asks: 0, fetched: null, backed_up: null }) : failed(unread));
    const waiting = { saves: saves ? ["1"] : [], at: commit_read ? "made up" : null, asks: 0, in_doubt: false, repository: true, damaged: may_disconnect === "damaged" };
    host.waiting = () => (waiting_unread === null ? Promise.resolve(waiting) : failed(waiting_unread));
    const { action, replaces } = await drawn(host);
    if (action && !replaces) unasked.push(damage);
    // Only what can't be told from any other failure has no button.
    else assert.equal(action, unread === "other" ? null : "refresh", damage);
  }
  assert.deepEqual(unasked, ["only a fetch meets it", "only a fetch meets it"]);
});
