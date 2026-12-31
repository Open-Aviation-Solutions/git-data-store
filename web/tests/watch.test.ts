// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the page keeps of its own syncs, and what the icon comes to show by it,
// over the made-up host.

import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";

import { following, type Came, type Sent, type SyncIcon } from "../src/index.ts";
import { SyncWatch } from "../src/watch.ts";
import { DAY, hostWith, MadeUpHost, NOTES, refusal } from "./made-up-host.ts";

// What fails is logged, as here on purpose.
beforeEach(() => void mock.method(console, "error", () => {}));

const sent = (kind: string | null = null, failed: string | null = null): Sent => ({ not_sent: kind ? { kind, why: "x" } : null, failed });
const OFFLINE = "You are offline, or your notes can’t be synced just now. Check your connection, then try again.";

/** The icon over `host`, once it has been read, and each name it had. */
async function over(host: MadeUpHost) {
  const names: (string | undefined)[] = [];
  const all: { icon: SyncIcon | null; isSaid: boolean }[] = [];
  const watch = new SyncWatch(host, (icon, isSaid) => (names.push(icon?.name), all.push({ icon, isSaid })));
  await watch.look();
  const now = () => all.at(-1)!.icon!;
  return { watch, names, all, now, press: (agreed?: boolean) => watch.press(now(), agreed) };
}

test("nothing is drawn until how things are is first read, and nothing is synced by itself, a damaged copy or not", async () => {
  for (const damaged of [false, true]) {
    const host = hostWith({ damaged, saves: ["1"] });
    const drawn: unknown[] = [];
    const watch = new SyncWatch(host, (icon) => drawn.push(icon));
    watch.knows({ busy: false });
    assert.deepEqual(drawn, []);
    await watch.look();
    await watch.askElsewhere();
    watch.knows({ busy: true });
    watch.heard({ kind: "sign_in_ended", why: "x" });
    assert.deepEqual(host.calls, []);
  }
});

test("Sync now syncs: the icon turns meanwhile, and says why it failed, once it was asked for, until all is synced", async () => {
  const host = hostWith({ saves: ["1"], fails: { kind: "unreachable", why: "x" } });
  const { watch, names, now, press } = await over(host);
  // The page's own, that nobody asked for: nothing is said of being offline.
  await watch.during(() => host.sync());
  assert.deepEqual([now().outcome, now().says.includes(OFFLINE)], ["", false]);
  names.length = 0;
  await press();
  assert.deepEqual([names[0], names.at(-1), now().outcome], ["Syncing", "1 change not synced yet", OFFLINE]);
  host.fails = null;
  await press();
  assert.deepEqual([now().name, now().outcome], ["Synced", ""]);
  // All synced since: another that nobody asked for says nothing again.
  Object.assign(host, { saves: ["2"], fails: { kind: "unreachable", why: "x" } });
  await watch.during(() => host.sync());
  assert.deepEqual([now().name, now().outcome], ["1 change not synced yet", ""]);
});

test("a sync that rejects is said by its kind, or, with none, as unanswered; and the next one is still made", async () => {
  const host = hostWith({ saves: ["1"] });
  const { sync } = host;
  const { now, press } = await over(host);
  host.sync = () => Promise.reject(refusal("unreachable"));
  await press();
  assert.equal(now().outcome, OFFLINE);
  host.sync = () => Promise.reject(new Error("made up"));
  await press();
  assert.deepEqual([now().outcome, now().turning, now().disabled], ["Your changes could not be synced. Try again.", false, false]);
  host.sync = sync;
  await press();
  assert.equal(now().name, "Synced");
});

test("one sync is made at a time, in the order they were asked for", async () => {
  const host = new MadeUpHost();
  const { watch, now } = await over(host);
  const made: string[] = [];
  const slow = (name: string) => async () => (made.push(`${name} begins`), await new Promise((done) => setTimeout(done, 5)), made.push(`${name} ends`), sent());
  await Promise.all([watch.during(slow("first")), watch.during(slow("second"))]);
  assert.deepEqual(made, ["first begins", "first ends", "second begins", "second ends"]);
  assert.equal(now().turning, false);
});

test("an earlier reading that ends after a later one is let go", async () => {
  const host = new MadeUpHost();
  const { watch, names } = await over(host);
  names.length = 0;
  const { syncState } = host;
  let release = () => {};
  const held = new Promise<void>((done) => (release = done));
  host.syncState = async () => (await held, { state: "waiting", waiting: 9, in_question: 0, asks: 0, fetched: null, backed_up: null });
  const first = watch.look();
  await new Promise((done) => setTimeout(done, 1));
  host.syncState = syncState;
  await watch.look();
  release();
  await first;
  assert.deepEqual(names, ["Synced"]);
});

test("a damaged copy is replaced only by a Refresh that was agreed to, once, and never by a plain sync, whose words then ask", async () => {
  const host = hostWith({ damaged: true, saves: ["1"] });
  const { watch, now, press } = await over(host);
  assert.ok(now().replaces);
  await press();
  await press(false);
  assert.deepEqual(host.calls, []);
  // Out of reach, the damaged one is left, and why is said.
  host.fails = { kind: "unreachable", why: "x" };
  await press(true);
  assert.deepEqual([host.calls, now().action, !!now().replaces, now().outcome], [["replaceDamaged"], "refresh", true, OFFLINE]);
  // The page's own leaves it, and the agreement was for that once.
  host.fails = null;
  await watch.during(() => host.sync());
  assert.ok(host.damaged && now().replaces);
  await press(true);
  assert.deepEqual([host.calls.at(-1), host.damaged, now().name], ["replaceDamaged", false, "Synced"]);
});

test("damage that only a sync came upon is asked about until one has fetched, whatever came between", async () => {
  const host = hostWith({ saves: ["1"] });
  const { watch, now } = await over(host);
  await watch.during(async () => sent("damaged"));
  for (const kind of [null, "unreachable", "disk"]) {
    if (kind) await watch.during(async () => sent(kind));
    assert.deepEqual([now().action, !!now().replaces, now().needsYou], ["refresh", true, true], String(kind));
  }
  await watch.during(async () => sent("moved_on"));
  assert.deepEqual([now().action, now().replaces], ["sync", null]);
  // Or another window's has.
  await watch.during(async () => sent("damaged"));
  const state = await host.syncState();
  host.syncState = async () => ({ ...state, fetched: DAY + 60 });
  await watch.look();
  assert.deepEqual([now().action, now().replaces], ["sync", null]);
});

test("agreed to over a copy mended meanwhile, by a sync it waited for, it only syncs", async () => {
  const host = hostWith({ damaged: true });
  const { watch, press } = await over(host);
  const mending = watch.during(async () => ((host.damaged = false), sent()));
  await Promise.all([mending, press(true)]);
  assert.deepEqual(host.calls, ["sync"]);
});

test("Start again hands over the saves and the commit that were shown; refused, as they are no longer so, that is said, with the new warning", async () => {
  const host = hostWith({ saves: ["1"], disagreement: "made up" });
  const { now, press } = await over(host);
  const given: unknown[] = [];
  const { startAgain } = host;
  host.startAgain = (warned) => (given.push(warned), startAgain.call(host, warned));
  host.saves = ["1", "2"];
  await press();
  assert.deepEqual([host.saves, host.disagreement], [["1", "2"], "made up"]);
  assert.deepEqual([now().action, now().warns], ["again", { saves: ["1", "2"], at: "made-up-commit" }]);
  assert.match(now().outcome, /^It did not start again, as what is on this device has changed/);
  assert.ok(now().says.includes(now().outcome));
  await press();
  assert.deepEqual(given, [{ saves: ["1"], at: "made-up-commit" }, { saves: ["1", "2"], at: "made-up-commit" }]);
  assert.equal(now().name, "Synced");
});

test("Start again hands over what was shown as it was pressed, though what is there was read again before its turn", async () => {
  const host = hostWith({ saves: ["1"], disagreement: "made up" });
  const { watch, now, press } = await over(host);
  const saving = watch.during(async () => ((host.saves = ["1", "2"]), sent("disagreement")));
  await Promise.all([saving, press()]);
  assert.deepEqual([host.calls, host.saves, now().action], [["startAgain"], ["1", "2"], "again"]);
  assert.match(now().outcome, /^It did not start again/);
});

test("Start again refused as an earlier sync may still arrive is not offered until a sync has answered", async () => {
  const host = hostWith({ saves: ["1"], disagreement: "made up" });
  const { now, press } = await over(host);
  const { startAgain } = host;
  host.startAgain = () => Promise.reject(refusal("in_doubt"));
  await press();
  assert.deepEqual([now().action, now().outcome], ["sync", ""]);
  assert.match(now().says[0] as string, /so it can’t start again yet/);
  host.startAgain = startAgain;
  await press();
  assert.equal(now().action, "again");
});

test("a sign-in that has ended is said until somebody signs in, or the server takes it, and not once a sync was only out of reach", async () => {
  const host = hostWith({ saves: ["1"] });
  const { watch, now } = await over(host);
  const isSignedOut = () => now().action === null && /sign-in has ended/.test(JSON.stringify(now().says[0]));
  const ENDED = { kind: "sign_in_ended", why: "x" };
  watch.heard(ENDED);
  assert.ok(isSignedOut());
  await watch.during(async () => sent("unreachable"));
  assert.ok(isSignedOut());
  watch.heard(null);
  assert.equal(now().action, "sync");
  watch.heard(ENDED);
  await watch.askElsewhere();
  assert.equal(now().action, "sync");
  host.changedElsewhere = () => Promise.reject(refusal("token_refused"));
  await watch.askElsewhere();
  assert.match(JSON.stringify(now().says[0]), /refused/);
  await watch.during(async () => sent());
  assert.equal(now().action, "sync");
  // An answer of before a sync that was refused since says nothing of that.
  host.changedElsewhere = async () => (await watch.during(async () => sent("sign_in_ended")), false);
  await watch.askElsewhere();
  assert.ok(isSignedOut());
  watch.heard(null);
  // Out of reach is not the person's to put right, and says nothing.
  host.changedElsewhere = () => Promise.reject(refusal("unreachable"));
  await watch.askElsewhere();
  assert.equal(now().needsYou, false);
  // Nor does signing in settle anything else, as that a sync failed.
  host.fails = { kind: "unreachable", why: "x" };
  await watch.press(now());
  watch.heard(null);
  assert.equal(now().outcome, OFFLINE);
});

test("over a damaged copy, that nothing changed elsewhere says nothing of the sign-in, as the server wasn’t asked", async () => {
  const host = hostWith({ damaged: true });
  const { watch, now } = await over(host);
  await watch.during(() => host.sync());
  watch.heard({ kind: "sign_in_ended", why: "x" });
  await watch.askElsewhere();
  assert.equal(now().action, null);
});

test("changed elsewhere is said until the records have synced since; and an answer of before a sync, or a save, is let go", async () => {
  const host = hostWith({ changed: true });
  const { watch, now } = await over(host);
  await watch.askElsewhere();
  assert.equal(now().name, "Changed elsewhere");
  // Synced by another window, it is no longer so.
  const state = await host.syncState();
  const { syncState } = host;
  host.syncState = async () => ({ ...state, fetched: DAY + 60 });
  await watch.look();
  assert.equal(now().name, "Synced");
  host.syncState = syncState;
  await watch.look();
  for (const meanwhile of [() => watch.during(async () => sent()), async () => void (host.saves = ["1"])]) {
    host.changedElsewhere = async () => (await meanwhile(), true);
    await watch.askElsewhere();
    assert.doesNotMatch(JSON.stringify(now().says), /changed elsewhere/);
  }
});

test("why a sync failed goes once another window has synced, but that something here can’t be read", async () => {
  for (const [failed, name] of [[null, "Synced"], ["x", "Sync needs you"]] as const) {
    const host = hostWith({ fails: { kind: "unreachable", why: "x" } });
    const { watch, now, press } = await over(host);
    host.sync = async () => sent("unreachable", failed);
    await press();
    assert.match(now().outcome, /^You are offline/);
    const state = await host.syncState();
    host.syncState = async () => ({ ...state, fetched: DAY + 60 });
    await watch.look();
    assert.equal(now().name, name);
    assert.doesNotMatch(now().outcome, /offline/);
  }
});

test("while one logbook is changed for another there is no icon, and there is once what is read is of the one shown", async () => {
  const host = new MadeUpHost();
  const { watch, all, now } = await over(host);
  host.shown = false;
  watch.knows({});
  assert.equal(all.at(-1)!.icon, null);
  host.shown = true;
  await watch.look();
  assert.equal(now().name, "Synced");
});

test("the host is asked whether why it needs the person is before them already, and only where it does", async () => {
  const host = new MadeUpHost();
  const asked: [string, Came][] = [];
  const { watch, all } = await over(Object.assign(host, { isSaid: (leads: string, came: Came) => (asked.push([leads, came]), true) }));
  assert.deepEqual([asked, all.at(-1)!.isSaid], [[], false]);
  watch.heard({ kind: "sign_in_ended", why: "x" });
  assert.deepEqual([asked, all.at(-1)!.isSaid], [[["came", sent("sign_in_ended")]], true]);
});

test("what a sync came to follows what the last did: a warning stays until it is settled", () => {
  const after = (before: Came, now: Came) => following(before, now, NOTES);
  const ended = sent("sign_in_ended");
  for (const now of [sent("unreachable"), sent("disk"), "unanswered", null] as Came[]) assert.deepEqual(after(ended, now), sent("sign_in_ended"));
  for (const now of [sent(), sent("moved_on"), sent("not_taken"), sent("repository_public")]) assert.deepEqual(after(ended, now), now);
  // Damage is kept apart, so that why a Refresh failed can be said.
  assert.deepEqual(after(sent("damaged"), sent("unreachable")), sent("unreachable"));
  assert.deepEqual(after(ended, sent("damaged")), ended);
  assert.deepEqual(after(sent("unreachable"), sent("disk")), sent("disk"));
  assert.equal(after(sent("unreachable"), "unanswered"), "unanswered");
  // That something can't be read stays where nothing was answered of it, and no longer.
  assert.deepEqual(after(sent(null, "x"), "unanswered"), { not_sent: { kind: "unanswered", why: "" }, failed: "x" });
  assert.deepEqual(after(sent(null, "x"), sent()), sent());
});
