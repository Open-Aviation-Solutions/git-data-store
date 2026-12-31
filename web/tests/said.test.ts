// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the popover holds as it is drawn again while it is open, and what a
// screen reader is told, over a face that only writes down what it is given,
// and the made-up host.

import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";

import { lineText, START_AGAIN_REOPEN, type Replaces } from "../src/index.ts";
import { SyncSaid, type Face, type PopoverShown } from "../src/said.ts";
import { SyncWatch } from "../src/watch.ts";
import { hostWith, MadeUpHost } from "./made-up-host.ts";

beforeEach(() => void mock.method(console, "error", () => {}));

const OFFLINE = "You are offline, or your notes can’t be synced just now. Check your connection, then try again.";

/** The icon over `host`, once it has been read; what is said, from the page and from inside the popover; and the popover. */
async function over(host: MadeUpHost) {
  const heard: string[] = [];
  const asked: string[] = [];
  const it = { popover: null as PopoverShown | null, answer: async (_: Replaces): Promise<boolean | null> => false, isShown: false, isClosed: false, focused: [] as string[], inside: "" };
  const face: Face = {
    icon: (icon) => void (it.isShown = !!icon),
    popover: (shown) => void (it.popover = shown),
    close: () => void (it.isClosed = true),
    say: (words) => void heard.push(`page: ${words}`),
    sayInside: (words) => void ((it.inside = words), words && heard.push(`inside: ${words}`)),
    focusPopover: () => void it.focused.push("popover"),
    refocus: () => void it.focused.push("button"),
    ask: (question) => (asked.push(question.heading), it.answer(question)),
  };
  const said = new SyncSaid(face);
  const watch = new SyncWatch(host, (icon, isSaid) => said.show(icon, isSaid));
  await watch.look();
  const press = () => said.press(watch.pressed());
  const open = async () => (said.opens(), watch.look());
  return { it, heard, asked, said, watch, press, open };
}

const disagreeing = () => hostWith({ saves: ["1"], disagreement: "made up" });

test("neither the first drawing is said, nor the same again, nor a sync that nobody asked for, but for what it changed", async () => {
  const host = hostWith({ saves: ["1"] });
  const { heard, watch } = await over(host);
  await watch.look();
  assert.deepEqual(heard, []);
  await watch.during(() => host.sync(), "made-up-notes");
  assert.deepEqual(heard, ["page: Synced"]);
  // Nor what a save under way disables.
  host.saves = ["2"];
  watch.knows({ busy: true });
  await watch.look();
  assert.equal(heard.length, 1);
  watch.knows({ busy: false });
  assert.deepEqual(heard.slice(1), ["page: 1 change not synced yet"]);
});

test("where it needs the person, why is said with its name, as it is first drawn too, and only its name where that is before them already", async () => {
  const ENDED = "Sync needs you. Your sign-in has ended. Sign in on your Profile.";
  assert.match((await over(disagreeing())).heard[0], /^page: Sync needs you\. 1 change not synced yet\. The changes waiting on this device no longer match/);
  for (const [isSaid, words] of [[undefined, ENDED], [() => true, "Sync needs you"]] as const) {
    const { heard, watch } = await over(hostWith({ isSaid }));
    for (let i = 0; i < 2; i += 1) watch.heard({ kind: "sign_in_ended", why: "x" });
    assert.deepEqual(heard, [`page: ${words}`]);
  }
  // Open, what comes is said inside.
  const { heard, watch, open } = await over(new MadeUpHost());
  await open();
  watch.heard({ kind: "sign_in_ended", why: "x" });
  assert.deepEqual(heard, [`inside: ${ENDED}`]);
});

test("while the popover is open, every change under it is said inside, as nothing outside it is heard", async () => {
  const host = hostWith({ saves: ["1"], isSaid: () => true });
  const { heard, said, watch, open } = await over(host);
  await open();
  await watch.during(() => host.sync(), "made-up-notes");
  watch.heard({ kind: "sign_in_ended", why: "x" });
  assert.deepEqual(heard, ["inside: Synced", "inside: Sync needs you. Your sign-in has ended. Sign in on your Profile."]);
  said.closes();
  watch.heard(null);
  assert.equal(heard.at(-1), "page: Synced");
});

test("a question that can’t be asked is no agreement, and the button still works", async () => {
  const host = hostWith({ damaged: true });
  const { it, press, open } = await over(host);
  await open();
  it.answer = () => Promise.reject(new Error("made up"));
  await assert.rejects(press());
  assert.deepEqual(host.calls, []);
  it.answer = async () => true;
  await press();
  assert.deepEqual(host.calls, ["replaceDamaged"]);
});

test("what its button came to is said inside, with the focus given back; or from the page, once it was closed", async () => {
  const host = hostWith({ saves: ["1"], fails: { kind: "unreachable", why: "x" } });
  const { it, heard, said, press, open } = await over(host);
  await open();
  assert.deepEqual(it.popover, { name: "1 change not synced yet", says: ["1 change is not synced yet.", it.popover!.says[1]], button: "Sync now", disabled: false });
  await press();
  assert.deepEqual([heard.at(-1), it.focused.at(-1), it.popover!.says.at(-1)], [`inside: ${OFFLINE}`, "button", OFFLINE]);
  // The same again is said again.
  const count = heard.length;
  await press();
  assert.equal(heard.slice(count).filter((one) => one === `inside: ${OFFLINE}`).length, 1);
  const pressed = press();
  said.closes();
  await pressed;
  assert.equal(heard.at(-1), `page: ${OFFLINE}`);
  host.fails = null;
  await open();
  await press();
  assert.deepEqual([heard.at(-1), it.popover!.name, it.popover!.button], ["inside: Synced", "Synced", "Refresh"]);
});

test("one press does one thing: another, or one while it is disabled, does nothing", async () => {
  const host = hostWith({ saves: ["1"] });
  const { watch, press } = await over(host);
  await Promise.all([press(), press()]);
  watch.knows({ busy: true });
  await press();
  assert.deepEqual(host.calls, ["sync"]);
});

test("a disagreement that a sync finds with the popover open is warned of, and starts nothing again until it is opened afresh", async () => {
  const host = hostWith({ saves: ["1"] });
  const { it, heard, said, press, open } = await over(host);
  await open();
  host.disagreement = "made up";
  await press();
  assert.deepEqual([it.popover!.button, it.popover!.says.at(-1), it.focused.at(-1)], ["", START_AGAIN_REOPEN, "popover"]);
  assert.match(heard.at(-1)!, /^inside: The changes waiting .* Start again goes back .* To start again, close this and open it again\.$/);
  await press();
  assert.deepEqual(host.calls, ["sync"]);
  said.closes();
  await open();
  assert.equal(it.popover!.button, "Start again");
  await press();
  assert.deepEqual([host.calls, it.popover!.name], [["sync", "startAgain"], "Synced"]);
});

test("Start again over what is no longer what was warned of is refused; that is said, with the new warning, and it is offered once that was opened", async () => {
  const host = disagreeing();
  const { it, heard, said, press, open } = await over(host);
  await open();
  // Another window saves meanwhile.
  host.saves = ["1", "2"];
  await press();
  assert.deepEqual(host.saves, ["1", "2"]);
  assert.match(heard.at(-1)!, /^inside: It did not start again, as what is on this device has changed.* Start again goes back .* close this and open it again\.$/);
  assert.equal(it.popover!.button, "");
  // It leads there, and only there: once Start again is offered, its warning does.
  const leads = () => String(it.popover!.says[0]);
  assert.deepEqual([/^It did not start again/.test(leads()), it.popover!.says.at(-1), it.popover!.says.length], [true, START_AGAIN_REOPEN, 5]);
  said.closes();
  await open();
  assert.match(leads(), /Start again goes back/);
  await press();
  assert.equal(it.popover!.name, "Synced");
});

test("a warning that comes to be of something else while it is open takes Start again away too", async () => {
  const host = disagreeing();
  const { it, said, watch, press, open } = await over(host);
  await open();
  assert.equal(it.popover!.button, "Start again");
  host.at = "another-commit";
  await watch.look();
  await press();
  assert.deepEqual([it.popover!.button, host.calls], ["", []]);
  said.closes();
  await open();
  assert.equal(it.popover!.button, "Start again");
});

test("Refresh over a damaged copy asks first: declined, nothing is called and that is said; agreed, it is replaced, and asked again the next time", async () => {
  const host = hostWith({ damaged: true });
  const { it, asked, heard, press, open } = await over(host);
  await open();
  await press();
  assert.deepEqual([host.calls, asked, heard.at(-1)], [[], ["Replace the damaged copy of your notes?"], "inside: Not refreshed: the copy of your notes on this device was left as it is."]);
  assert.equal(it.focused.at(-1), "button");
  it.answer = async () => true;
  await press();
  assert.deepEqual([host.calls, host.damaged, it.popover!.name], [["replaceDamaged"], false, "Synced"]);
  // Agreed to for that once.
  it.answer = async () => false;
  host.damaged = true;
  await open();
  await press();
  assert.deepEqual([host.calls, asked.length, host.damaged], [["replaceDamaged"], 3, true]);
  // And nothing is asked where there is nothing to replace.
  host.damaged = false;
  await open();
  await press();
  assert.deepEqual([host.calls.at(-1), asked.length], ["sync", 3]);
});

test("the popover is closed as other records come to be shown, and nothing is drawn of these", async () => {
  const host = new MadeUpHost();
  const { it, watch, open } = await over(host);
  await open();
  host.shown = false;
  watch.knows({});
  assert.deepEqual([it.isShown, it.isClosed], [false, true]);
});

test("a question that the page closed, as other records are shown, was not declined: nothing is said of it, nor done", async () => {
  const host = hostWith({ damaged: true });
  const { it, heard, watch, press, open } = await over(host);
  await open();
  const before = heard.length;
  it.answer = async () => (Object.assign(host, { records: "others", damaged: false }), await watch.otherRecords(), null);
  await press();
  assert.deepEqual([host.calls, heard.slice(before).filter((words) => /Not refreshed/.test(words))], [[], []]);
  it.answer = async () => false;
  host.damaged = true;
  await open();
  await press();
  assert.match(heard.at(-1)!, /Not refreshed/);
});

test("of a press that did nothing, as other records were shown before its turn, nothing is said, nor of why these last failed to sync", async () => {
  const host = hostWith({ records: "others", saves: ["1"], fails: { kind: "unreachable", why: "x" } });
  const { it, heard, watch, press, open } = await over(host);
  await press();
  assert.equal(heard.at(-1), `page: ${OFFLINE}`);
  // Before the page has said so too, with the popover open still.
  for (const isTold of [true, false]) {
    host.records = "made-up-notes";
    await watch.otherRecords();
    if (!isTold) await open();
    heard.length = 0;
    const change = watch.during(async () => ((host.records = "others"), isTold && (await watch.otherRecords()), { not_sent: null, failed: null, fetched: true }), "made-up-notes");
    await Promise.all([change, press()]);
    assert.deepEqual([host.calls, heard, it.isShown], [["sync"], [], true]);
  }
});

test("where Start again is taken away, why the sync came to nothing is said once, first, with its link", async () => {
  const host = hostWith({ saves: ["1"] });
  const { it, press, open } = await over(host);
  await open();
  host.sync = async () => ((host.disagreement = "made up"), { not_sent: { kind: "repository_public", why: "x" }, failed: null, fetched: false });
  await press();
  const lines = it.popover!.says.map(lineText);
  assert.deepEqual([it.popover!.button, new Set(lines).size, lines.at(-1)], ["", lines.length, START_AGAIN_REOPEN]);
  assert.deepEqual(it.popover!.says[0], ["Your notes on GitHub are not private, so nothing is synced. Your ", "Profile", " says what to do."]);
});

test("that a damaged copy was replaced is said once: by a sync nobody asked for, after what a press came to, and beside why it failed", async () => {
  const TOLD = "The copy of your notes on this device was damaged, and a new one from GitHub was put in its place. The damaged one is kept on this device, but can’t be opened here.";
  // Come upon by the sync's own fetch, by the page or by the button, with the popover open or not.
  const damaged = () => hostWith({ row: { damage: "made up", state: "synced", unread: null, waiting_unread: null, saves: 0, commit_read: true, may_disconnect: null, replaced_by: ["refresh"] } });
  for (const isOpen of [false, true]) {
    for (const isPressed of [false, true]) {
      const host = damaged();
      const { it, heard, said, watch, press, open } = await over(host);
      if (isOpen) await open();
      await (isPressed ? press() : watch.during(() => host.sync(), "made-up-notes"));
      const told = () => heard.filter((words) => words.includes(TOLD));
      assert.deepEqual([told(), heard.at(-1)], [[`${isOpen ? "inside" : "page"}: Synced. ${TOLD}`], told()[0]]);
      await watch.look();
      assert.equal(told().length, 1);
      if (!isOpen) await open();
      assert.ok(it.popover!.says.includes(TOLD));
      // Until the popover that said it has closed, and a sync has fetched since.
      await watch.during(() => host.sync(), "made-up-notes");
      assert.ok(it.popover!.says.includes(TOLD));
      watch.popoverClosed(said.closes());
      await open();
      assert.ok(it.popover!.says.includes(TOLD));
      await watch.during(() => host.sync(), "made-up-notes");
      assert.ok(!it.popover!.says.includes(TOLD));
      assert.equal(told().length, 1);
      // Another is said too, though in the same words; and none again as others were shown between.
      host.row = damaged().row;
      await watch.during(() => host.sync(), "made-up-notes");
      assert.deepEqual([told().length, heard.at(-1)], [2, `inside: Synced. ${TOLD}`]);
      said.closes();
      said.show(null);
      await watch.look();
      assert.equal(told().length, 2);
    }
  }
  // Read, and closed, as another sync turns, or as others are shown: it was told all the same.
  for (const isTurning of [true, false]) {
    const host = damaged();
    const { it, said, watch, open } = await over(host);
    const sync = (run = () => host.sync()) => watch.during(run, "made-up-notes");
    await sync();
    await open();
    assert.ok(it.popover!.says.includes(TOLD));
    if (isTurning) await sync(async () => (assert.ok(said.icon!.turning), watch.popoverClosed(said.closes()), { not_sent: null, failed: null, fetched: false }));
    else {
      host.records = "others";
      const others = watch.otherRecords();
      assert.equal(said.icon, null);
      watch.popoverClosed(said.closes());
      await others;
      host.records = "made-up-notes";
      await watch.otherRecords();
    }
    await sync();
    await open();
    assert.ok(!it.popover!.says.includes(TOLD));
  }
  // Nothing could be sent, too: both are said, why first.
  const host = damaged();
  const synced = host.sync.bind(host);
  host.sync = async () => ({ ...(await synced()), not_sent: { kind: "not_taken", why: "x" } });
  const { heard, press, open } = await over(host);
  await open();
  await press();
  assert.deepEqual(heard.slice(-1), [`inside: Your changes were not taken. Try again. ${TOLD}`]);
});

test("a copy replaced while Refresh asks, whose question is then closed, or that then does nothing, is said to have been all the same", async () => {
  const TOLD = /^(page|inside): Sync needs you\. .* was damaged, and a new one from GitHub was put in its place\. /;
  for (const isOpen of [false, true]) {
    for (const closes of [true, false]) {
      const host = hostWith({ damaged: true });
      const { it, heard, said, watch, open } = await over(host);
      if (isOpen) await open();
      let isReplaced = false;
      it.answer = async () => {
        await watch.during(async () => ({ not_sent: { kind: "repository_public", why: "x" }, failed: null, fetched: true, replaced: { kept: true } }), "made-up-notes");
        isReplaced = !!said.icon!.tells;
        assert.ok(!heard.some((words) => TOLD.test(words)));
        return closes ? null : true;
      };
      // It does nothing, as where others were shown by its turn.
      await said.press(async () => false);
      assert.ok(isReplaced);
      assert.equal(heard.filter((words) => TOLD.test(words)).length, 1, heard.join("\n"));
      await watch.look();
      assert.equal(heard.filter((words) => TOLD.test(words)).length, 1);
      assert.equal(it.focused.includes("button"), isOpen && !closes);
    }
  }
});
