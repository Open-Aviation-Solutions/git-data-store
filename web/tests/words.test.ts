// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Every word the package answers, over all the states, the kinds and the facts
// that its words turn on, rather than as its source has them.

import assert from "node:assert/strict";
import { test } from "node:test";

import { kindsWorded } from "../src/failures.ts";
import { cameWords, SYNC_BUTTON, syncIcon, type Came, type SyncState } from "../src/index.ts";
import { NOTES } from "./made-up-host.ts";

const said = new Set<string>();
const collect = (value: unknown): void => {
  if (typeof value === "string") said.add(value);
  else if (value && typeof value === "object") Object.values(value).forEach(collect);
};

const both = [false, true];
const known = [null, ...both];
const STATES = ["damaged", "none", "on_this_device", "disagreement", "in_doubt", "in_question", "waiting", "synced", null] as const;
const COUNTS = [[0, 0, 0], [1, 0, 0], [2, 2, 1], [0, 3, 2]];
const kinds = [...Object.keys(kindsWorded(NOTES)), "replay_failed", "a later kind"];
const cames: Came[] = [null, "unanswered", { not_sent: null, failed: "x" }, ...kinds.map((kind) => ({ not_sent: { kind, why: "x" }, failed: null }))];

function collectAll(): void {
  collect(SYNC_BUTTON);
  for (const button of [...Object.values(SYNC_BUTTON), ""] as const) for (const came of cames) collect(cameWords(came, button, NOTES));
  for (const state of STATES)
    for (const [waiting, in_question, asks] of COUNTS)
      for (const fetched of [null, 1766000000]) {
        const read = { state: state ?? "waiting", why: "x", waiting, in_question, asks, fetched, backed_up: fetched } as SyncState;
        for (const at of [null, "x", undefined])
          for (const damaged of known)
            for (const repository of known)
              for (const refused of both)
                for (const flags of [{}, { unread: true }, { changed: true }, { notOffered: "x" }, { busy: true }, { syncing: true }, { stopped: "connecting" }, { stopped: "disconnecting" }] as const)
                  for (const came of [null, cames[2], cames[3]])
                    collect(syncIcon({ sync: state && read, before: read, asks, warns: at === undefined ? null : { saves: ["1"], at }, repository, refused, damaged, stopped: null, changed: false, syncing: false, asked: false, busy: false, came, ...flags }, NOTES));
      }
}

test("no words of the package's name an application, what its records are, or how they are synced", () => {
  collectAll();
  const words = [...said].filter((one) => /\s/.test(one));
  // What it says in each corner is among them, so that this reads what a person would.
  for (const one of [/is damaged/, /can’t be read, so nothing/, /changes were not synced/, /Start again goes back/, /can’t start again yet/, /Disconnecting/, /to settle/, /Finish it/, /any change waiting/, /finds out/, /tries again/, /Reload/, /can’t be shown/, /make room/, /later version/])
    assert.ok(words.some((word) => one.test(word)), String(one));
  const unsaid = /\b(send\w*|sent|push\w*|fetch\w*|commit\w*|repositor\w+|git|back(ed|ing)? up|browser|records?|logbooks?|checklists?|train\w*|pilots?|instructors?|flights?|lessons?)\b/i;
  assert.deepEqual(words.filter((one) => unsaid.test(one)), []);
});
