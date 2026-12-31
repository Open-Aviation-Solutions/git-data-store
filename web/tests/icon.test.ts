// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the sync icon shows in each state. The first part is pilot-training's
// cases, the second pilot-logbook's. Where the package does otherwise than an
// application in one, the test says "not as" it. Every difference found is in
// the description of git-data-store#112, for the owner.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { syncIcon, type Called, type SaysLine, type Unsent, type SyncFacts, type SyncIcon, type SyncState, type Warned } from "../src/index.ts";
import { BOOK, NOTES } from "./made-up-host.ts";

type State = SyncState["state"];
const WARNED: Warned = { saves: ["1"], at: "made up" };
/** The icon in `state`, last fetched on 18 December 2025, and with every change synced on the 6th. */
const icon = (state: State, counts: Partial<SyncState> = {}, facts: Partial<SyncFacts> = {}, called: Called = NOTES) =>
  syncIcon(
    {
      sync: { state, waiting: 0, in_question: 0, asks: 0, fetched: 1766000000, backed_up: 1765000000, ...counts } as SyncState,
      ofOthers: false, before: null, stopped: null, asks: null, warns: state === "disagreement" ? WARNED : null, repository: state !== "on_this_device", refused: false, damaged: false, changed: false, syncing: false, asked: false, busy: false, came: null, ...facts,
    },
    called,
  );
const text = (line: SaysLine): string => (typeof line === "string" ? line : line.slice(0, 3).join(""));
const came = (kind: string | null, failed: string | null = null): Unsent => ({ not_sent: kind ? { kind, why: "x" } : null, failed });
const [FETCHED, BACKED_UP] = [/^Last synced 1[78] December 2025 at \d+:\d\d [ap]m\.$/, /^Last synced [67] December 2025 at \d+:\d\d [ap]m\.$/];
const OFFLINE = came("unreachable");
const SIGN_IN = ["token_refused", "no_token", "sign_in_ended", "not_kept", "not_for_repository"];
const SAID_OFFLINE = "You are offline, or your notes can’t be synced just now. Check your connection, then try again.";
const DISAGREED =
  "The changes waiting on this device no longer match its copy of your notes, so nothing can be saved or synced. Start again goes back to your notes as they were last synced, " +
  "and tries each change waiting here over them again once your notes can be synced. One that no longer fits is asked about. Anything else on this device that isn’t on GitHub will not be kept.";
const CANT_TELL = "It can’t be told just now whether your notes are synced.";
const ANSWER_IT = ["1 change needs your answer. ", "Answer it", ".", "answers"];

test("each state has its icon, badge, name and button", () => {
  const shows = (state: State, counts: Partial<SyncState> = {}, facts: Partial<SyncFacts> = {}) => {
    const it = icon(state, counts, facts)!;
    return [it.icon, it.badge, it.name, it.action];
  };
  assert.equal(icon("none"), null);
  assert.deepEqual(shows("on_this_device"), ["cloud-offline-outline", "", "Not synced with GitHub", null]);
  assert.deepEqual(shows("synced"), ["cloud-done-outline", "", "Synced", "refresh"]);
  assert.deepEqual(shows("waiting", { waiting: 1 }), ["cloud-upload-outline", "1", "1 change not synced yet", "sync"]);
  assert.deepEqual(shows("in_doubt", { waiting: 2 }), ["cloud-outline", "2", "Sync needs you. 2 changes not synced yet", "sync"]);
  assert.deepEqual(shows("waiting", { waiting: 2 }, { syncing: true }), ["sync-outline", "", "Syncing", "sync"]);
  // Those that need an answer are not among the badge's, but are named; those only to be tried again are, as any not synced.
  assert.deepEqual(shows("in_question", { waiting: 2, in_question: 1, asks: 1 }), ["cloud-outline", "2", "Sync needs you. 2 changes not synced yet, 1 more to settle", "sync"]);
  assert.deepEqual(shows("in_question", { in_question: 1, asks: 1 }), ["cloud-outline", "", "Sync needs you. 1 change to settle", "sync"]);
  assert.deepEqual(shows("in_question", { in_question: 1 }), ["cloud-upload-outline", "1", "1 change not synced yet", "sync"]);
  assert.deepEqual(shows("in_question", { waiting: 1, in_question: 2, asks: 1 }), ["cloud-outline", "2", "Sync needs you. 2 changes not synced yet, 1 more to settle", "sync"]);
  assert.deepEqual(shows("disagreement", { waiting: 1 }), ["cloud-outline", "1", "Sync needs you. 1 change not synced yet", "again"]);
  assert.equal(shows("disagreement", { waiting: 1 }, { refused: true }).at(-1), "sync");
  assert.deepEqual(shows("damaged"), ["cloud-outline", "", "Sync needs you", "refresh"]);
});

test("only synced is named so; Start again is only ever beside its warning, which leads; and Refresh over a copy that can’t be used is always asked about", () => {
  const states = ["on_this_device", "synced", "disagreement", "in_doubt", "in_question", "waiting", "damaged"] as const;
  for (const state of states)
    for (const waiting of [0, 2])
      for (const refused of [false, true])
        for (const syncing of [false, true])
          for (const at of ["made up", null]) {
            const it = icon(state, { waiting }, { refused, syncing, ...(state === "disagreement" && { warns: { ...WARNED, at } }) })!;
            assert.equal(it.name === "Synced", state === "synced" && !syncing);
            assert.equal(it.action === "again", state === "disagreement" && !refused && at !== null);
            assert.deepEqual(it.warns, it.action === "again" ? WARNED : null);
            if (it.action === "again" && !syncing) assert.equal(it.says[0], DISAGREED);
            assert.equal(!!it.replaces, state === "damaged" || (state === "disagreement" && at === null));
            if (it.replaces) assert.equal(it.action, "refresh");
          }
});

test("it needs the person in the states that are theirs to settle, after not connected and syncing, and says which first", () => {
  const needs = (state: State, counts: Partial<SyncState> = {}, facts: Partial<SyncFacts> = {}) => icon(state, counts, facts)!.needsYou;
  for (const state of ["disagreement", "damaged", "in_doubt"] as const) {
    assert.ok(needs(state), state);
    assert.ok(!needs(state, {}, { syncing: true }), state);
  }
  assert.ok(needs("in_question", { in_question: 1, asks: 1 }));
  for (const state of ["synced", "waiting"] as const) {
    assert.ok(!needs(state, { waiting: 1 }, { came: OFFLINE }), state);
    assert.ok(needs(state, {}, { unread: true }), state);
  }
  // One only to be tried again needs nothing.
  assert.ok(!needs("in_question", { in_question: 1 }));
  assert.ok(!needs("on_this_device", {}, { unread: true }));
  assert.equal(icon("on_this_device", {}, { unread: true })!.says[1], "Your notes could not be read, so they are not shown.");
  const unread = icon("synced", {}, { unread: true })!;
  assert.deepEqual([unread.name, unread.says[0]], ["Sync needs you", "Your notes could not be read, so they are not shown. Refresh tries again."]);
  // Nor is a change answered there, as nothing is shown to answer it in.
  assert.equal(icon("in_question", { in_question: 1, asks: 1 }, { unread: true })!.says[1], "1 change needs your answer.");
});

test("a sign-in that has ended is said first, with a link to Profile, whether or not any wait", () => {
  for (const kind of SIGN_IN)
    for (const waiting of [0, 2]) {
      const it = icon(waiting ? "waiting" : "synced", { waiting }, { came: came(kind) })!;
      assert.deepEqual([it.needsYou, it.name, it.badge], [true, waiting ? "Sync needs you. 2 changes not synced yet" : "Sync needs you", waiting ? "2" : ""]);
      assert.equal(it.says[0][1], "Profile");
      assert.equal(it.says.filter((line) => typeof line !== "string").length, 1);
    }
});

test("changed elsewhere leads over synced alone, and is said under what leads over it, with the button there is", () => {
  const changed = (state: State, counts: Partial<SyncState> = {}, facts: Partial<SyncFacts> = {}) => icon(state, counts, { changed: true, ...facts })!;
  const it = changed("synced");
  assert.deepEqual([it.icon, it.name, it.badge, it.action, it.needsYou], ["cloud-download-outline", "Changed elsewhere", "", "refresh", false]);
  assert.equal(it.says[0], "Your notes have changed elsewhere.");
  assert.match(it.says[1] as string, FETCHED);
  const waiting = changed("waiting", { waiting: 2 });
  assert.deepEqual([waiting.icon, waiting.name, waiting.badge, waiting.action], ["cloud-upload-outline", "2 changes not synced yet", "2", "sync"]);
  const asked = changed("in_question", { waiting: 2, in_question: 1, asks: 1 });
  assert.deepEqual([asked.needsYou, asked.badge], [true, "2"]);
  for (const { says } of [waiting, asked]) assert.ok(says.includes(it.says[0]));
  assert.equal(changed("synced", {}, { syncing: true }).name, "Syncing");
  assert.equal(changed("on_this_device").name, "Not synced with GitHub");
});

test("the popover says the rest", () => {
  assert.deepEqual(icon("on_this_device")!.says.map(text), ["Your notes are kept on this device, and are not synced with GitHub. To use them across devices, connect them to GitHub in your Profile."]);
  assert.match(text(icon("synced")!.says[0]), FETCHED);
  assert.deepEqual(icon("synced", { fetched: null, backed_up: null })!.says, ["Synced."]);
  const [count, last, ...more] = icon("waiting", { waiting: 2 })!.says;
  assert.equal(count, "2 changes are not synced yet.");
  // Fetched since, as by a sync whose changes were not taken, they are synced no later.
  assert.match(last as string, BACKED_UP);
  assert.deepEqual(more, []);
  assert.deepEqual(icon("waiting", { waiting: 2, backed_up: null })!.says, ["2 changes are not synced yet."]);
  assert.deepEqual(icon("in_question", { waiting: 1, in_question: 2, asks: 2 })!.says.slice(0, 2), [["2 changes need your answer. ", "Answer them", ".", "answers"], "1 change is not synced yet."]);
  assert.equal(icon("in_doubt", { waiting: 1 })!.says[0], "A sync from this device may have arrived without being noted. Sync now finds out.");
  assert.deepEqual(icon("synced", {}, { syncing: true })!.says, ["Refreshing your notes…"]);
  assert.deepEqual(icon("waiting", { waiting: 1 }, { syncing: true })!.says, ["Syncing your changes…"]);
});

test("why the last sync asked for failed is said, naming the button there is", () => {
  const waiting = icon("waiting", { waiting: 1 }, { came: OFFLINE })!;
  assert.deepEqual([waiting.outcome, waiting.says.at(-1)], [SAID_OFFLINE, SAID_OFFLINE]);
  assert.equal(icon("synced", {}, { came: OFFLINE })!.says.at(-1), SAID_OFFLINE);
  assert.match(icon("synced", {}, { came: came(null, "x") })!.outcome, /then choose Refresh\.$/);
  assert.equal(icon("waiting", { waiting: 1 }, { came: "unanswered" })!.outcome, "Your changes could not be synced. Try again.");
  // Refused as they disagree, a plain sync is explained by the warning alone; but where the state isn't that, it is said.
  assert.equal(icon("disagreement", { waiting: 1 }, { came: came("disagreement") })!.outcome, "");
  assert.match(icon("synced", {}, { sync: null, came: came("disagreement") })!.outcome, /^The changes waiting on this device no longer match/);
  // Nothing of a change where none waits.
  for (const nothing of ["unanswered", came("other")] as const) assert.equal(icon("synced", {}, { came: nothing })!.outcome, "Your notes could not be refreshed. Try again.");
});

test("a sync refused as the records on GitHub aren't known to be private is said in every state, with a link to Profile", () => {
  for (const kind of ["repository_public", "repository_internal", "visibility_not_said", "repository_not_listed", "installation_suspended", "installation_unreadable"])
    for (const state of ["synced", "waiting", "in_question", "in_doubt", "disagreement", "damaged"] as const) {
      const it = icon(state, { waiting: state === "synced" || state === "damaged" ? 0 : 1 }, { came: came(kind) })!;
      const line = it.says[state === "disagreement" || state === "damaged" ? 1 : 0];
      assert.ok(it.needsYou && it.name.startsWith("Sync needs you"));
      assert.ok(typeof line !== "string" && line[1] === "Profile", `${kind} ${state}`);
      assert.equal(text(line), it.outcome);
      assert.match(it.outcome, /on GitHub are (not )?private, so nothing is synced\. Your Profile says what to do\.$/);
    }
  // With records that can't be read here either, both are said.
  assert.match(text(icon("synced", {}, { came: came("repository_public", "x") })!.says[0]), /says what to do\. Some changes, or parts of your notes, can’t be read/);
  // Any other reason has no link.
  assert.equal(typeof icon("waiting", { waiting: 1 }, { came: OFFLINE })!.says.at(-1), "string");
});

test("changes in question are led to from every state that would take an answer: while it syncs, and where the state can’t be read; not during a save, nor while syncing is held", () => {
  assert.deepEqual(icon("in_question", { in_question: 1, asks: 1 })!.says[0], ANSWER_IT);
  assert.equal(icon("in_question", { in_question: 1, asks: 1 }, { came: OFFLINE })!.outcome, SAID_OFFLINE);
  assert.ok(!JSON.stringify(icon("in_question", { in_question: 1 })).includes("nswer"));
  // As it is read now, or, where that can't be either, as it last was.
  const before: SyncState = { state: "in_question", waiting: 1, in_question: 1, asks: 1, fetched: null, backed_up: null };
  const now = (asks: number | null, last: SyncState | null) => icon("synced", {}, { sync: null, before: last, asks })!;
  assert.deepEqual([now(1, null).name, now(1, null).says[0]], ["Sync needs you. 1 change to settle", ANSWER_IT]);
  assert.deepEqual([now(0, before).name, now(0, before).says], ["Sync can’t be checked", [CANT_TELL, "When last read, 1 change was not synced yet."]]);
  const it = icon("synced", {}, { sync: null, before })!;
  assert.deepEqual([it.needsYou, it.name, it.badge], [true, "Sync needs you. 1 change to settle", ""]);
  assert.deepEqual(it.says, [ANSWER_IT, CANT_TELL, "When last read, 1 change was not synced yet."]);
  assert.deepEqual(icon("in_question", { in_question: 1, asks: 1 }, { syncing: true })!.says, ["Syncing your changes…", ANSWER_IT]);
  assert.equal(icon("in_question", { in_question: 1, asks: 1 }, { busy: true })!.says[0], "1 change needs your answer.");
  assert.equal(icon("disagreement", { waiting: 1, in_question: 1, asks: 1 }, { syncing: true })!.says[1], "1 change needs your answer.");
  // A copy that is damaged and can still be read takes an answer.
  assert.deepEqual(icon("in_question", { in_question: 1, asks: 1 }, { damaged: true })!.says[1], ANSWER_IT);
});

test("a state that can’t be read is neither synced nor nothing, and says what it last was", () => {
  const before: SyncState = { state: "waiting", waiting: 1, in_question: 0, asks: 0, fetched: null, backed_up: null };
  const it = icon("synced", {}, { sync: null, before, came: "unanswered" })!;
  assert.deepEqual([it.icon, it.badge, it.name, it.action], ["cloud-outline", "", "Sync can’t be checked", "sync"]);
  assert.deepEqual(it.says, [CANT_TELL, "When last read, 1 change was not synced yet.", "Your changes could not be synced. Try again."]);
  assert.deepEqual(icon("synced", {}, { sync: null })!.says, [CANT_TELL]);
  assert.equal(icon("synced", {}, { sync: null, syncing: true })!.says[0], "Syncing your notes…");
  const neither = icon("synced", {}, { sync: null, unread: true, damaged: null, repository: null })!;
  assert.deepEqual([neither.name, neither.needsYou, neither.action], ["Sync needs you", true, null]);
  assert.deepEqual(neither.says.map(text), ["Your notes could not be read, so they are not shown.", CANT_TELL, "What can be done here can’t be read. Your Profile says more."]);
});

test("as the page is loaded with its records unread and no state, what is known is said all the same", () => {
  const loaded = (facts: Partial<SyncFacts>) => icon("synced", {}, { sync: null, unread: true, damaged: null, repository: null, ...facts })!;
  const damaged = loaded({ damaged: true });
  assert.deepEqual([damaged.action, !!damaged.replaces], ["refresh", true]);
  assert.match(damaged.says[0] as string, /can’t be read, so nothing can be saved\. If your notes are on GitHub, Refresh can take a new one/);
  const before: SyncState = { state: "in_question", waiting: 0, in_question: 1, asks: 1, fetched: null, backed_up: null };
  for (const facts of [{ asks: 1 }, { before }]) assert.ok(loaded(facts).says.includes("1 change needs your answer."));
  assert.ok(loaded({ came: came("sign_in_ended") }).says.map(text).includes("Your sign-in has ended. Sign in on your Profile."));
});

test("with no copy, what waits is still said, and Refresh takes a copy with nothing to ask: not as either application, which shows no icon", () => {
  const it = icon("none", { waiting: 1, in_question: 2, asks: 1 })!;
  assert.deepEqual([it.name, it.badge, it.action, it.replaces, it.leads], ["Sync needs you. 2 changes not synced yet, 1 more to settle", "2", "refresh", null, "none"]);
  assert.deepEqual(it.says.slice(0, 3), ["There is no copy of your notes on this device, only the changes waiting to be synced. Refresh takes one from GitHub.", "1 change needs your answer.", "2 changes are not synced yet."]);
  // Sync now would be refused while an earlier sync may still arrive; Refresh is not, nor for an update to make first.
  assert.equal(icon("none", { waiting: 1 }, { refused: true, notOffered: "Update first." })!.action, "refresh");
});

test("with no repository known of, and no state, it says that the records are not synced with GitHub, and offers nothing", () => {
  const it = icon("synced", {}, { sync: null, repository: false })!;
  assert.deepEqual([it.icon, it.name, it.action, it.says], ["cloud-offline-outline", "Not synced with GitHub", null, icon("on_this_device")!.says]);
});

test("a connect or a disconnect stopped part-way is named, and only Profile finishes it", () => {
  for (const stopped of ["connecting", "disconnecting"] as const) {
    const it = icon("synced", {}, { sync: null, stopped, came: "unanswered" })!;
    assert.deepEqual([it.icon, it.needsYou, it.name, it.action, it.outcome, it.says.length], ["cloud-outline", true, "Sync needs you", null, "", 1]);
    assert.match(text(it.says[0]), new RegExp(`^${stopped} your notes`, "i"));
    assert.equal(it.says[0][1], "Profile");
  }
});

test("what its first line is of is told: what the last sync came to, or the state", () => {
  const refused = { came: came("token_refused") };
  assert.equal(icon("synced", {}, refused)!.leads, "came");
  assert.equal(icon("in_question", { in_question: 1, asks: 1 }, refused)!.leads, "came");
  for (const state of ["disagreement", "damaged"] as const) assert.equal(icon(state, { waiting: 1 }, { came: came("repository_public") })!.leads, state);
  assert.equal(icon("in_doubt", { waiting: 1 })!.leads, "in_doubt");
  for (const it of [icon("in_question", { in_question: 1, asks: 1 }), icon("synced"), icon("synced", {}, { unread: true })]) assert.equal(it!.leads, "");
});

// pilot-logbook's cases, of records called by one name.

const book = (state: State, counts: Partial<SyncState> = {}, facts: Partial<SyncFacts> = {}) => icon(state, counts, facts, BOOK)!;

test("a damaged copy needs the person, and Refresh, asked about first, takes a new one; with nowhere to take it from, it is only said", () => {
  const it = book("damaged");
  assert.deepEqual([it.icon, it.needsYou, it.name, it.action], ["cloud-outline", true, "Sync needs you", "refresh"]);
  assert.equal(it.says[0], "The copy of your book on this device is damaged. If your book is on GitHub, Refresh can take a new one from there in its place.");
  const started = book("damaged", {}, { repository: false });
  assert.deepEqual([started.says[0], started.action, started.replaces], ["The copy of your book on this device is damaged.", null, null]);
  // Why a Refresh came to nothing is said, but for that it is damaged, which is said already.
  assert.equal(book("damaged", {}, { came: "unanswered" }).outcome, "Your book could not be refreshed. Try again.");
  assert.equal(book("damaged", {}, { came: came("damaged") }).outcome, "");
  assert.doesNotMatch(JSON.stringify(book("damaged", {}, { repository: false, came: OFFLINE })), /try again/i);
});

test("a Refresh over a damaged copy is warned of: what is kept, and what may not be", () => {
  assert.deepEqual(book("damaged").replaces, {
    heading: "Replace the damaged copy of your book?",
    words: "If your book is on GitHub, Refresh can take a new copy from there in its place. With a new copy, anything on this device that isn’t on GitHub will no longer be in your book. The damaged copy is kept on this device, but can’t be opened here.",
    declined: "Not refreshed: the copy of your book on this device was left as it is.",
  });
  assert.equal(
    book("damaged", { waiting: 1 }).replaces!.words,
    "If your book is on GitHub, Refresh can take a new copy from there in its place, and try each change waiting here over it. One that no longer fits is asked about. With a new copy, anything else on this device that isn’t on GitHub will no longer be in your book. The damaged copy is kept on this device, but can’t be opened here.",
  );
});

test("a copy that can’t be read, with changes waiting over it, in doubt or not, offers Refresh, asked about, and not Sync now or Start again, with an update to make first too", () => {
  for (const refused of [false, true])
    for (const notOffered of ["", "Update your book first."]) {
      const it = book("disagreement", { waiting: 1 }, { warns: { saves: ["1"], at: null }, refused, notOffered, came: came("damaged") });
      assert.deepEqual([it.needsYou, it.name, it.action, it.warns, it.outcome], [true, "Sync needs you. 1 change not synced yet", "refresh", null, ""]);
      assert.equal(it.says[0], "The copy of your book on this device can’t be read, so nothing can be saved. If your book is on GitHub, Refresh can take a new one from there in its place.");
      assert.match(it.replaces!.words, /try each change waiting here over it/);
    }
});

test("damage that the host or a sync tells of, and the state doesn’t, offers Refresh alone, asked about, whatever the state: not as pilot-training, which says to try again", () => {
  for (const facts of [{ damaged: true }, { came: came("damaged") }, { sync: null, damaged: true }] as Partial<SyncFacts>[])
    for (const state of ["synced", "waiting", "in_question", "in_doubt", "disagreement"] as const)
      for (const notOffered of ["", "Update your book first."]) {
        const it = book(state, { waiting: 1 }, { ...facts, notOffered });
        assert.deepEqual([it.action, it.needsYou, it.outcome, !!it.replaces], ["refresh", true, "", true]);
        assert.match(it.says[0] as string, /^The copy of your book on this device .* If your book is on GitHub, Refresh can take a new one from there in its place\.$/);
        assert.doesNotMatch(JSON.stringify(it), /try again|sync now|start again/i);
        assert.equal(it.leads, facts.sync === null ? "" : "damaged");
      }
  // How many wait isn't known with the state.
  assert.match(book("synced", {}, { sync: null, damaged: true }).replaces!.words, /and try any change waiting here over it\. One that no longer fits is asked about\./);
});

test("where it isn’t known whether the copy is damaged, there is no button, and that is said: not as pilot-training, which offers Sync now", () => {
  const reload = "What can be done here can’t be read just now. Reload the page.";
  for (const state of ["synced", "waiting", "in_question", "in_doubt", "disagreement"] as const) {
    const it = book(state, { waiting: 1 }, { damaged: null, repository: null, refused: null, warns: null, came: OFFLINE });
    assert.deepEqual([it.action, it.warns, it.replaces, it.outcome], [null, null, null, ""], state);
    assert.ok(it.says.includes(reload), state);
    assert.doesNotMatch(JSON.stringify(it), /try again|sync now|start again/i);
  }
  // Nor is Start again offered where nobody can be told what it is of.
  assert.equal(book("disagreement", { waiting: 1 }, { warns: null }).action, null);
  // Nor would reloading help where the state can't be read either.
  assert.deepEqual(icon("synced", {}, { sync: null, damaged: null, repository: null })!.says.map(text), [CANT_TELL, "What can be done here can’t be read. Your Profile says more."]);
});

test("over damage that is known, Refresh, asked about, is offered where it isn’t known whether there is a repository; and nothing where there is none", () => {
  for (const [state, facts] of [["damaged", {}], ["synced", { damaged: true }], ["synced", { sync: null, damaged: true }]] as [State, Partial<SyncFacts>][]) {
    const it = book(state, {}, { ...facts, repository: null });
    assert.deepEqual([it.action, !!it.replaces], ["refresh", true]);
    assert.doesNotMatch(JSON.stringify(it), /Reload/);
    // A state that needs a repository, where there is none, is of other records.
    const nowhere = icon(state, {}, { ...facts, repository: false }, BOOK);
    assert.equal(nowhere?.action ?? null, null);
    assert.equal(!nowhere, state === "synced" && facts.sync !== null);
  }
});

test("why the changes and the copy disagree is said, in the package’s words for each reason of the crate’s: not as pilot-training, nor in the crate’s, as pilot-logbook", () => {
  const { disagreements } = JSON.parse(readFileSync(new URL("from-the-crate.json", import.meta.url), "utf8")) as { disagreements: string[] };
  const disagreeing = (why: string, facts: Partial<SyncFacts> = {}) => book("disagreement", { waiting: 1, why } as Partial<SyncState>, facts);
  const found = (it: SyncIcon) => it.says.filter((line) => text(line).startsWith("Found on this device: "));
  const [unread, ...reasons] = disagreements;
  assert.equal(new Set(reasons.map((why) => text(found(disagreeing(why))[0]))).size, 3);
  for (const why of reasons) assert.deepEqual(found(disagreeing(why, { damaged: true })), []);
  // That the copy can't be read is damage, whatever else could be read.
  for (const warns of [WARNED, null]) assert.deepEqual([disagreeing(unread, { warns }).action, !!disagreeing(unread, { warns }).replaces], ["refresh", true]);
  // Only a sync finds how they last synced, and the crate refuses to start again until one has: Sync now, as for a sync in doubt, which is said first.
  const notFound = disagreements[2];
  for (const why of reasons) assert.deepEqual([disagreeing(why).action, !!disagreeing(why).warns], why === notFound ? ["sync", false] : ["again", true], why);
  assert.match(text(disagreeing(notFound).says[0]), /^The changes waiting .* It can’t start again until it has synced\. Choose Sync now once you are online, then Start again if that is offered\.$/);
  assert.match(text(disagreeing(notFound, { refused: true }).says[0]), /may have arrived without being noted/);
  assert.doesNotMatch(JSON.stringify(disagreeing(notFound, { notOffered: "Update first." }).says), /Sync now|Start again/);
  // One not known here is not shown: that they disagree is said still.
  assert.doesNotMatch(JSON.stringify(disagreeing("a later reason")), /a later reason|Found on/);
  assert.match(disagreeing("a later reason").says[0] as string, /no longer match its copy/);
});

test("changes only to be tried again are said not to be shown, as pilot-logbook does: not as pilot-training", () => {
  assert.deepEqual(book("in_question", { waiting: 1, in_question: 2, asks: 1, backed_up: null }).says.slice(1), ["2 changes are not synced yet.", "1 of them can’t be shown in your book yet."]);
});

test("a sign-in known to have ended is warned of before any sync is tried, where the page says so, as pilot-logbook does", () => {
  assert.equal(text(book("synced", {}, { came: came("sign_in_ended") }).says[0]), "Your sign-in has ended. Sign in on your Profile.");
});

test("a state of other records than those shown has no icon, whatever it is, as pilot-logbook does: where the host says so, or where it doesn’t go with there being a repository or none", () => {
  for (const state of ["none", "on_this_device", "synced", "waiting", "in_question", "in_doubt", "disagreement", "damaged"] as const)
    for (const facts of [{}, { syncing: true }, { stopped: "connecting" }, { came: came("sign_in_ended") }, { damaged: true }] as Partial<SyncFacts>[])
      assert.equal(icon(state, { waiting: 1 }, { ofOthers: true, ...facts }), null, state);
  for (const state of ["synced", "waiting", "in_question", "in_doubt", "disagreement"] as const) {
    assert.equal(icon(state, { waiting: 1 }, { repository: false }), null, state);
    assert.ok(icon(state, { waiting: 1 }, { repository: null }), state);
  }
  assert.equal(icon("on_this_device", {}, { repository: true }), null);
  // With no copy, or one damaged, what is kept here is said still.
  for (const state of ["none", "damaged"] as const) assert.ok(icon(state, { waiting: 1 }, { repository: false }), state);
});

test("a sign-in that has ended is said before anything else, linked to Profile, with no button of any kind, as pilot-logbook does", () => {
  for (const kind of SIGN_IN)
    for (const state of ["synced", "waiting", "in_question", "in_doubt", "disagreement", "damaged", "none", null] as const)
      for (const facts of [{}, { unread: true }, { damaged: true }, { damaged: null }] as Partial<SyncFacts>[]) {
        const it = book(state ?? "synced", { waiting: 1 }, { came: came(kind), ...(!state && { sync: null }), ...facts });
        assert.deepEqual([it.needsYou, it.action, it.warns, it.replaces, it.leads, it.says[0][1]], [true, null, null, null, "came", "Profile"], `${kind} ${state}`);
        assert.match(text(it.says[0]), /sign/i);
        assert.doesNotMatch(JSON.stringify(it), /Sync now|Start again|Refresh|Try again|Reload/);
      }
  // What else holds syncing is said after it, and the badge is as it was.
  const held = book("disagreement", { waiting: 1 }, { came: came("sign_in_ended") });
  assert.deepEqual([held.badge, held.name], ["1", "Sync needs you. 1 change not synced yet"]);
  assert.match(held.says[1] as string, /no longer match its copy/);
  // One only not renewed just now is tried again; and a host may have such a kind of its own.
  assert.equal(book("waiting", { waiting: 1 }, { came: came("sign_in_refused") }).action, "sync");
  const own = { ...BOOK, kinds: { made_up: { says: "Sign in on your Profile.", signIn: true } } };
  assert.equal(icon("waiting", { waiting: 1 }, { came: came("made_up") }, own)!.action, null);
});

test("one with no repository says that it is not synced with GitHub, linking to Profile, with no button", () => {
  const it = book("on_this_device");
  assert.deepEqual([it.icon, it.name, it.badge, it.action], ["cloud-offline-outline", "Not synced with GitHub", "", null]);
  assert.deepEqual(it.says, [["Your book is kept on this device, and is not synced with GitHub. To use it across devices, connect it to GitHub in your ", "Profile", "."]]);
});

test("synced, it last did so when it was fetched, or when every change was last there, whichever is later; with changes waiting, only then", () => {
  const [earlier, later] = [1765000000, 1766000000];
  const last = (state: State, fetched: number | null, backed_up: number | null) => book(state, { waiting: state === "waiting" ? 1 : 0, fetched, backed_up }).says.map(text).find((line) => line.startsWith("Last")) ?? "";
  assert.match(last("synced", later, earlier), FETCHED);
  assert.match(last("synced", earlier, later), FETCHED);
  assert.match(last("waiting", later, earlier), BACKED_UP);
  assert.equal(last("waiting", later, null), "");
  assert.equal(last("synced", null, null), "");
});

test("a sync that may still arrive needs the person whatever waits, and no signing out is spoken of: not as pilot-logbook, which asks only where a change is to be tried again, and names it as a way out", () => {
  assert.doesNotMatch(JSON.stringify(book("in_doubt", { waiting: 1 })), /sign out/i);
  for (const counts of [{ waiting: 1 }, { in_question: 1 }]) assert.deepEqual([book("in_doubt", counts).needsYou, book("in_doubt", counts).action], [true, "sync"]);
});

test("changes that need an answer are counted apart from the badge: not as pilot-logbook, whose badge counts them too", () => {
  const it = book("in_question", { waiting: 2, in_question: 1, asks: 1 });
  assert.deepEqual([it.needsYou, it.badge, it.name], [true, "2", "Sync needs you. 2 changes not synced yet, 1 more to settle"]);
});

test("while it syncs, the changes that need an answer are still led to: not as pilot-logbook, which says only that it syncs", () => {
  assert.deepEqual(book("in_question", { in_question: 1, asks: 1 }, { syncing: true }).says, ["Syncing your changes…", ANSWER_IT]);
});

test("while the page is busy, or a sync or refresh is under way, its button is disabled", () => {
  assert.equal(book("synced").disabled, false);
  assert.equal(book("synced", {}, { busy: true }).disabled, true);
  assert.equal(book("waiting", { waiting: 1 }, { busy: true }).disabled, true);
  const syncing = book("waiting", { waiting: 1 }, { syncing: true, asked: true });
  assert.deepEqual([syncing.icon, syncing.badge, syncing.turning, syncing.disabled, syncing.asked], ["sync-outline", "", true, true, true]);
  assert.deepEqual(book("synced", {}, { syncing: true }).says, ["Refreshing your book…"]);
});

test("where the host offers no sync, there is no button to sync changes with, and it says why; Refresh stays where nothing waits", () => {
  const notOffered = "Update your book first.";
  const it = book("waiting", { waiting: 1 }, { notOffered, came: OFFLINE });
  assert.deepEqual([it.action, it.needsYou, it.says.at(-1), it.outcome], [null, false, notOffered, ""]);
  assert.equal(book("synced", {}, { notOffered }).action, "refresh");
  assert.deepEqual([book("disagreement", { waiting: 1 }, { notOffered }).action, book("disagreement", { waiting: 1 }, { notOffered }).warns], [null, null]);
  // Why they disagree is said, and no button that isn't there.
  for (const refused of [false, true])
    assert.equal(book("disagreement", { waiting: 1 }, { notOffered, refused }).says[0], "The changes waiting on this device no longer match its copy of your book, so nothing can be saved or synced.");
  // What needs the person is said still.
  assert.match(book("waiting", { waiting: 1 }, { notOffered, came: came(null, "x") }).outcome, /it is to be put right there\.$/);
  assert.doesNotMatch(JSON.stringify(book("in_doubt", { waiting: 1 }, { notOffered })), /Sync now/);
});

test("a sign-in that has ended always has a link to Profile, whatever words the host gives it", () => {
  for (const [says, line] of [
    ["Your sign-in has run out.", ["Your sign-in has run out. Go to your ", "Profile", "."]],
    ["See your Profile, please.", ["See your ", "Profile", ", please."]],
    ["", ["Go to your ", "Profile", "."]],
  ] as const) {
    const shown = icon("synced", {}, { came: came("lapsed") }, { ...NOTES, kinds: { lapsed: { says, signIn: true } } })!;
    assert.deepEqual([shown.says[0], shown.action, shown.outcome], [line, null, line.join("")]);
  }
});

test("that a damaged copy was replaced is said whoever asked for the sync, and that it is kept only where it is, and is no warning", () => {
  const says = "The copy of your notes on this device was damaged, and a new one from GitHub was put in its place.";
  for (const [kept, words] of [[true, `${says} The damaged one is kept on this device, but can’t be opened here.`], [false, says]] as const) {
    const it = icon("synced", {}, { replaced: { kept } })!;
    assert.deepEqual([it.name, it.needsYou, it.says[0], it.tells?.words, it.outcome], ["Synced", false, words, words, ""]);
    // After what needs the person, which is first.
    const ended = icon("waiting", { waiting: 1 }, { replaced: { kept }, came: came("sign_in_ended") })!;
    assert.deepEqual([ended.leads, ended.says[1]], ["came", words]);
  }
  for (const replaced of [null, undefined]) assert.equal(icon("synced", {}, { replaced })!.tells, null);
});
