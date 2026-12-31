// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the icon answers over every combination of the facts: that it is true of
// them, and every word of it, rather than as its source has them.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { kindsWorded } from "../src/failures.ts";
import { cameWords, START_AGAIN_REOPEN, SYNC_BUTTON, syncIcon, type Came, type SyncFacts, type SyncState } from "../src/index.ts";
import { NOTES } from "./made-up-host.ts";

const said = new Set<string>();
const collect = (value: unknown): void => {
  if (typeof value === "string") said.add(value);
  else if (value && typeof value === "object") Object.values(value).forEach(collect);
};

const both = [false, true];
const known = [null, ...both];
const crate = JSON.parse(readFileSync(new URL("from-the-crate.json", import.meta.url), "utf8")) as { disagreements: string[] };
const STATES = ["damaged", "none", "on_this_device", "in_doubt", "in_question", "waiting", "synced", null] as const;
const COUNTS = [[0, 0, 0], [1, 0, 0], [2, 2, 1], [0, 3, 2]];
const kinds = [...Object.keys(kindsWorded(NOTES)), "replay_failed", "a later kind"];
const cames: Came[] = [null, "unanswered", { not_sent: null, failed: "x" }, ...kinds.map((kind) => ({ not_sent: { kind, why: "x" }, failed: null }))];
const CAME = cames.filter((came) => came === null || (came !== "unanswered" && (came.failed || ["damaged", "unreachable", "sign_in_ended"].includes(came.not_sent!.kind))));

/** The facts, in every combination that the crate can answer: the first two and `synced` with nothing waiting. */
function* everyFacts(): Generator<SyncFacts> {
  const states = [...STATES.map((state) => ({ state })), ...[...crate.disagreements, "a later reason"].map((why) => ({ state: "disagreement", why }) as const)];
  for (const read of states)
    for (const [waiting, in_question, asks] of COUNTS.slice(0, ["damaged", "on_this_device", "synced"].includes(read.state!) ? 1 : undefined))
      for (const at of read.state === "disagreement" ? [null, "x", undefined] : [undefined])
        for (const damaged of known)
          for (const repository of known)
            for (const refused of both)
              for (const unread of both)
                for (const syncing of both)
                  for (const changed of both)
                    for (const notOffered of ["", "Update first."])
                      for (const came of CAME) {
                        const last = { ...read, state: read.state ?? "waiting", waiting, in_question, asks, fetched: changed ? null : 1766000000, backed_up: null } as SyncState;
                        const warns = at === undefined ? null : { saves: ["1"], at };
                        // Read now, or with no state, only as last read.
                        const replaced = [null, { kept: refused }][Number(syncing !== changed)];
                        yield { replaced, ofOthers: false, sync: read.state && last, before: read.state ? null : last, asks: null, stopped: null, warns, repository, refused, damaged, unread, changed, notOffered, syncing, asked: false, busy: refused, came };
                      }
}

test("in every combination of the facts, nothing is said to be synced that may not be, no damaged copy is replaced unasked, and what is known is said", () => {
  for (const facts of everyFacts()) {
    const { sync, before, came } = facts;
    const [it, { waiting, in_question, asks }] = [syncIcon(facts, NOTES), (sync ?? before)!];
    const state = sync?.state;
    const damaged = facts.damaged || state === "damaged" || (state === "disagreement" && (facts.warns?.at === null || sync!.why === crate.disagreements[0])) || (came && came !== "unanswered" && came.not_sent?.kind === "damaged");
    const ok = (so: unknown, what: string) => so || assert.fail(`${what}: ${JSON.stringify({ facts, it })}`);
    if (!it) {
      // With nothing here; or read of other records, as a state that needs a repository where there is none, or the other way.
      const isOther = state && facts.repository !== null && !["none", "damaged"].includes(state) && facts.repository === (state === "on_this_device");
      ok((state === "none" && !waiting && !in_question) || isOther, "no icon");
      continue;
    }
    const says = JSON.stringify(it.says);
    if (it.name === "Synced" || says.includes('"Synced.')) ok(state === "synced" && !damaged && !facts.unread && !facts.changed && !facts.syncing, "synced");
    if (state === "on_this_device") continue;
    const isSignedOut = came && came !== "unanswered" && came.not_sent?.kind === "sign_in_ended";
    if (isSignedOut) ok(!it.action && (facts.syncing || (it.needsYou && it.says[0][1] === "Profile")), "an ended sign-in");
    else if (damaged) ok(facts.repository === false ? !it.action : it.action === "refresh" && it.replaces, "damaged");
    else ok(!it.replaces, "asked needlessly");
    if (state === "disagreement" && sync!.why === crate.disagreements[2]) ok(it.action !== "again", "a Start again that would be refused");
    if (facts.damaged === null && !damaged) ok(!it.action, "it may be damaged");
    // But that Start again comes after the Sync now there is.
    const named = says.replace("then Start again", "").match(/Sync now|Start again|Refresh\b/g) ?? [];
    ok(named.every((name) => it.action && name === SYNC_BUTTON[it.action]), "a button that isn't there");
    if (facts.replaced && !facts.syncing) ok(it.tells && it.says.includes(it.tells.words), "a copy that was replaced");
    if (asks) ok(says.includes(asks === 1 ? "1 change needs your answer." : `${asks} changes need your answer.`), "an answer");
  }
});

function collectAll(): void {
  collect(SYNC_BUTTON);
  collect(START_AGAIN_REOPEN);
  for (const button of [...Object.values(SYNC_BUTTON), ""] as const) for (const came of cames) collect(cameWords(came, button, NOTES));
  for (const facts of everyFacts()) collect(syncIcon(facts, NOTES));
  for (const stopped of ["connecting", "disconnecting"] as const) collect(syncIcon({ ...everyFacts().next().value!, sync: null, stopped }, NOTES));
}

test("no words of the package's name an application, what its records are, or how they are synced", () => {
  collectAll();
  const words = [...said].filter((one) => /\s/.test(one));
  // What it says in each corner is among them, so that this reads what a person would.
  for (const one of [/is damaged/, /can’t be read, so nothing/, /changes were not synced/, /Start again goes back/, /can’t start again yet/, /can’t start again until it has synced/, /Disconnecting/, /to settle/, /Finish it/, /any change waiting/, /The damaged copy is kept/, /The damaged one is kept/, /finds out/, /did not start again/, /close this and open/, /among those waiting/, /no copy/, /tries again/, /Reload/, /can’t be shown/, /make room/, /later version/])
    assert.ok(words.some((word) => one.test(word)), String(one));
  const unsaid = /\b(send\w*|sent|push\w*|fetch\w*|commit\w*|repositor\w+|git|back(ed|ing)? up|browser|records?|logbooks?|checklists?|train\w*|pilots?|instructors?|flights?|lessons?)\b/i;
  assert.deepEqual(words.filter((one) => unsaid.test(one)), []);
});
