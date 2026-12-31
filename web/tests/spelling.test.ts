// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The crate's spelling, from `from-the-crate.json`, which the crate's own test
// writes and holds itself to (`crates/git-data-store/src/page_tests.rs`).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { kindsWorded } from "../src/failures.ts";
import { syncIcon, type Replaced, type SyncState } from "../src/index.ts";
import { NOTES } from "./made-up-host.ts";

const crate = JSON.parse(readFileSync(new URL("from-the-crate.json", import.meta.url), "utf8")) as { sync_states: SyncState[]; replaced: Replaced[]; error_kinds: string[] };

// The compiler holds each of these to the type, whole: the tests hold them to the crate.
const FIELDS: { [Field in Exclude<keyof SyncState, "state">]: SyncState[Field] extends number ? ["number"] : ["number", "null"] } = {
  waiting: ["number"], in_question: ["number"], asks: ["number"], fetched: ["number", "null"], backed_up: ["number", "null"],
};
const STATES: Record<SyncState["state"], true> = { damaged: true, none: true, on_this_device: true, disagreement: true, in_doubt: true, in_question: true, waiting: true, synced: true };

const typeOf = (value: unknown) => (value === null ? "null" : typeof value);

test("the sync state is the crate's, in its states, its fields and what each holds", () => {
  assert.deepEqual(crate.sync_states.map(({ state }) => state), Object.keys(STATES));
  for (const { state, ...rest } of crate.sync_states) {
    assert.deepEqual(Object.keys(rest).sort(), [...Object.keys(FIELDS), ...(state === "disagreement" ? ["why"] : [])].sort(), state);
    if ("why" in rest) assert.equal(typeof rest.why, "string");
  }
  for (const [field, types] of Object.entries(FIELDS)) {
    const held = new Set(crate.sync_states.map((sync) => typeOf(sync[field as keyof typeof FIELDS])));
    assert.deepEqual([...held].sort(), [...types].sort(), field);
  }
});

test("what became of a copy that was replaced is the crate's, whole", () => {
  const both: Required<Replaced>[] = [{ kept: true }, { kept: false }];
  assert.deepEqual(crate.replaced, both);
});

test("each state the crate answers has an icon, where changes wait", () => {
  for (const sync of crate.sync_states) {
    const it = syncIcon({ sync, ofOthers: false, before: null, stopped: null, asks: null, warns: null, repository: sync.state !== "on_this_device", refused: false, damaged: false, changed: false, syncing: false, asked: false, busy: false, came: null }, NOTES);
    assert.ok(it, sync.state);
  }
});

/** The crate's kinds with no words of their own as a sync's, as none is what a sync comes to, or nothing more can be said of it. */
const NOT_WORDED = ["has_other_history", "connecting", "disconnecting", "replay_failed", "saves_not_in_history", "other_repository", "no_copy", "not_on_servers_branch", "commit_not_here", "other"];
/** Those that signing in answers, which are not the crate's `Error`. */
const SIGNING_IN = [
  "no_token", "sign_in_ended", "not_kept", "not_for_repository", "sign_in_refused", "not_now",
  "repository_public", "repository_internal", "visibility_not_said", "repository_not_listed", "installation_suspended", "installation_unreadable",
];

test("each kind of failure of the crate's is worded, or known not to be, and no other is taken for one", () => {
  // `records_changed` is the package's own, of `SyncHost.startAgain`.
  assert.deepEqual([...Object.keys(kindsWorded(NOTES)), ...NOT_WORDED].sort(), [...crate.error_kinds, ...SIGNING_IN, "records_changed"].sort());
});
