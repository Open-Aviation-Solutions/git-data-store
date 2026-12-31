// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The README's steps for `sync`, `replaceDamaged` and `startAgain`, as the
// made-up host does them, in each state that the crate's own test wrote
// (`from-the-crate.json`): what is called, and what the person then sees.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { beforeEach, mock, test } from "node:test";

import { COPY_UNREAD, lineText, type SyncIcon, type SyncState } from "../src/index.ts";
import { SyncWatch } from "../src/watch.ts";
import { hostWith, type Damage, type MadeUpHost } from "./made-up-host.ts";

beforeEach(() => void mock.method(console, "error", () => {}));

const crate = JSON.parse(readFileSync(new URL("from-the-crate.json", import.meta.url), "utf8")) as { sync_states: SyncState[]; disagreements: string[]; over_a_damaged_copy: Damage[] };
const HERE = "made-up-notes";

async function over(host: MadeUpHost) {
  let icon: SyncIcon | null = null;
  const watch = new SyncWatch(host, (drawn) => (icon = drawn));
  await watch.look();
  const now = () => icon!;
  /** Whether it says that a damaged copy was replaced and kept. */
  const tells = () => /was damaged, and a new one.* is kept/.test(now().tells?.words ?? "") && now().says.includes(now().tells!.words);
  return { watch, tells, now, says: () => now().says.map(lineText).join(" "), press: (agreed?: boolean) => watch.pressed()(now(), agreed), own: () => watch.during(() => host.sync(), HERE) };
}

test("over each damaged copy, no sync replaces what is known to be damaged, or can’t be read; and a Refresh agreed to does, once", async () => {
  for (const row of crate.over_a_damaged_copy) {
    const host = hostWith({ row, saves: row.saves ? ["1"] : [] });
    const { now, says, press, own, tells } = await over(host);
    const [name, isMetByFetch] = [`${row.damage}, ${row.saves}`, row.damage === "only a fetch meets it"];
    if (isMetByFetch) {
      await own();
      assert.deepEqual([host.replaced, now().name, tells()], [1, "Synced", true], name);
      continue;
    }
    const seen = [now().action, !!now().replaces, now().needsYou];
    // Nor again, as on a timer.
    for (let i = 0; i < 2; i += 1) await own();
    assert.deepEqual([host.replaced, now().action, !!now().replaces, now().needsYou], [0, ...seen], name);
    assert.deepEqual(await host.sync(), { not_sent: { kind: row.unread ?? "damaged", why: "made up" }, failed: null, fetched: false }, name);
    if (row.unread === "other") {
      assert.deepEqual([seen, /Your Profile says more\./.test(says())], [[null, false, false], true], name);
      await host.replaceDamaged();
      assert.equal(host.replaced, 0, name);
      continue;
    }
    assert.deepEqual(seen, ["refresh", true, true], name);
    await press(false);
    assert.equal(host.replaced, 0, name);
    await press(true);
    assert.deepEqual([host.replaced, now().name, host.saves, tells()], [1, "Synced", [], true], name);
  }
});

test("over each disagreement, the way out ends it, out of reach too, but where a new copy, or how they last synced, has to be asked for first", async () => {
  const [unread, , lastFetchedNotKnown] = crate.disagreements;
  assert.equal(unread, COPY_UNREAD);
  for (const disagreement of crate.disagreements) {
    const action: SyncIcon["action"] = disagreement === unread ? "refresh" : disagreement === lastFetchedNotKnown ? "sync" : "again";
    for (const isOffline of [false, true]) {
      const host = hostWith({ disagreement, saves: ["1"], fails: isOffline ? { kind: "unreachable", why: "x" } : null });
      const { now, press, own } = await over(host);
      assert.deepEqual([now().action, !!now().replaces], [action, action === "refresh"], disagreement);
      // One of the application's own drops nothing.
      if (isOffline) await own();
      assert.deepEqual([host.disagreement, host.saves], [disagreement, ["1"]]);
      await press(true);
      if (!isOffline) assert.deepEqual([now().name, host.disagreement, host.replaced], ["Synced", "", action === "refresh" ? 1 : 0], disagreement);
      else {
        assert.match(now().outcome, /^You are offline/, disagreement);
        assert.deepEqual([now().action, host.disagreement, host.saves, host.replaced], action === "again" ? ["sync", "", ["1"], 0] : [action, disagreement, ["1"], 0], disagreement);
      }
    }
  }
});

test("where how they last synced was lost, and they still disagree once synced, Start again is then offered, and goes ahead", async () => {
  const host = hostWith({ disagreement: crate.disagreements[2], behind: crate.disagreements[1], saves: ["1"] });
  const { now, press } = await over(host);
  for (const action of ["sync", "again"]) {
    assert.deepEqual([now().action, host.saves], [action, ["1"]]);
    await press();
  }
  assert.deepEqual([host.calls, now().name], [["sync", "startAgain"], "Synced"]);
});

test("Start again does nothing over a copy found damaged since it was warned of, nor once they disagree no longer", async () => {
  const warned = { saves: ["1"], at: "made-up-commit" };
  const damaged = hostWith({ disagreement: crate.disagreements[2], saves: ["1"], damaged: true });
  assert.equal((await damaged.startAgain(warned)).not_sent?.kind, "damaged");
  assert.deepEqual([damaged.replaced, damaged.disagreement], [0, crate.disagreements[2]]);
  await assert.rejects(hostWith({ saves: ["1"] }).startAgain(warned), { failure: { kind: "records_changed", why: "made up" } });
});

test("in each state of the crate’s, what its button does by the steps, and what is then shown", async () => {
  const facts: Record<SyncState["state"], [Partial<MadeUpHost>, SyncIcon["action"], string, string]> = {
    damaged: [{ damaged: true }, "refresh", "Sync needs you", "Synced"],
    none: [{ here: "none", saves: ["1"] }, "refresh", "Sync needs you. 1 change not synced yet", "Synced"],
    on_this_device: [{ here: "started" }, null, "Not synced with GitHub", "Not synced with GitHub"],
    disagreement: [{ disagreement: crate.disagreements[1], saves: ["1"] }, "again", "Sync needs you. 1 change not synced yet", "Synced"],
    in_doubt: [{ inDoubt: true, saves: ["1"] }, "sync", "Sync needs you. 1 change not synced yet", "Synced"],
    in_question: [{ saves: ["1", "2"], asked: ["2"] }, "sync", "Sync needs you. 1 change not synced yet, 1 more to settle", "Sync needs you. 1 change to settle"],
    waiting: [{ saves: ["1"] }, "sync", "1 change not synced yet", "Synced"],
    synced: [{}, "refresh", "Synced", "Synced"],
  };
  for (const { state } of crate.sync_states) {
    const [here, action, before, after] = facts[state];
    const host = hostWith(here);
    const { now, press, tells } = await over(host);
    assert.deepEqual([now().action, now().name], [action, before], state);
    await press(true);
    assert.deepEqual([now().name, host.replaced, tells()], [after, state === "damaged" ? 1 : 0, state === "damaged"], state);
  }
});

test("with no copy here and a change kept, what waits is answered though there is no commit, and Refresh takes a copy, with nothing to ask", async () => {
  const host = hostWith({ here: "none", saves: ["1"] });
  assert.deepEqual(await host.waiting(), { saves: ["1"], at: null, asks: 0, in_doubt: false, repository: true, damaged: false });
  const { now, press } = await over(host);
  assert.deepEqual([now().action, now().replaces], ["refresh", null]);
  await press();
  assert.deepEqual([host.here, host.replaced, now().name], ["repository", 0, "Synced"]);
});

test("damage only in a file of a change waiting is left by the first Refresh agreed to, which says so, and replaced by the next", async () => {
  const host = hostWith({ saveDamaged: true, saves: ["1"] });
  const { now, press } = await over(host);
  for (const replaced of [0, 1]) {
    assert.ok(now().replaces);
    await press(true);
    assert.equal(host.replaced, replaced);
  }
  assert.equal(now().name, "Synced");
});

test("Start again refused by the crate rejects as it was, with nothing fetched or changed", async () => {
  const warned = { saves: ["1"], at: "made-up-commit" };
  for (const [facts, kind] of [[{ disagreement: crate.disagreements[2] }, "disagreement"], [{ inDoubt: true }, "in_doubt"], [{ startAgainFails: "disk" }, "disk"], [{ saves: ["1", "2"] }, "records_changed"], [{ at: "another" }, "records_changed"], [{ here: "none" }, "records_changed"]] as const) {
    const host = hostWith({ disagreement: crate.disagreements[1], saves: ["1"], metByFetch: true, ...facts } as Partial<MadeUpHost>);
    const [saves, disagreement] = [[...host.saves], host.disagreement];
    await assert.rejects(host.startAgain(warned), { failure: { kind, why: "made up" } });
    assert.deepEqual([host.replaced, host.saves, host.disagreement], [0, saves, disagreement], kind);
  }
  // Warned with no copy here already, only a refresh is the way out.
  await assert.rejects(hostWith({ here: "none", saves: ["1"] }).startAgain({ saves: ["1"], at: null }), { failure: { kind: "disagreement", why: "made up" } });
});

test("where a save’s own refresh comes upon damage, the person is told that the copy was replaced", async () => {
  const host = hostWith({ metByFetch: true });
  const { watch, now, tells } = await over(host);
  await watch.during(() => host.save("1"), HERE);
  assert.deepEqual([host.replaced, now().name, tells()], [1, "1 change not synced yet", true]);
  // Known to be damaged, it is left as it is, as by a sync.
  const known = hostWith({ damaged: true });
  await (await over(known)).watch.during(() => known.save("1"), HERE);
  assert.deepEqual([known.replaced, known.saves], [0, ["1"]]);
});
