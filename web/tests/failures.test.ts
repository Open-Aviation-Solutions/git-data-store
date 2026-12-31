// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Why a sync came to nothing, in words.

import assert from "node:assert/strict";
import { test } from "node:test";

import { cameNeedsYou, cameWords, signInEnded, type Called, type Unsent } from "../src/index.ts";
import { BOOK, NOTES } from "./made-up-host.ts";

const came = (kind: string | null, failed: string | null = null): Unsent => ({ not_sent: kind ? { kind, why: "x" } : null, failed });

test("why changes were not synced is worded by its kind, never its why", () => {
  assert.equal(cameWords({ not_sent: { kind: "unreachable", why: "connection refused" }, failed: null }, "Sync now", BOOK), "You are offline, or your book can’t be synced just now. Check your connection, then try again.");
  assert.equal(cameWords(came("a later kind"), "Sync now", NOTES), "Your changes could not be synced. Try again.");
  assert.equal(cameWords(came("a later kind"), "Refresh", BOOK), "Your book could not be refreshed. Try again.");
  assert.equal(cameWords(came("token_refused"), "Sync now", NOTES), "Your sign-in was refused. Sign in again on your Profile.");
  for (const nothing of [null, came(null)]) assert.equal(cameWords(nothing, "Sync now", NOTES), "");
});

test("a verb agrees with what the records are called", () => {
  assert.equal(cameWords(came("moved_on"), "Sync now", NOTES), "Your notes were changed on another device meanwhile. Try again.");
  assert.equal(cameWords(came("moved_on"), "Sync now", BOOK), "Your book was changed on another device meanwhile. Try again.");
  assert.equal(cameWords(came("repository_public"), "Sync now", BOOK), "Your book on GitHub is not private, so nothing is synced. Your Profile says what to do.");
});

test("what can't be read by this version is said alike, whether the host tells it beside why nothing was sent or as why", () => {
  const words = cameWords(came(null, "x"), "Sync now", NOTES);
  assert.match(words, /They may be from a later version: update the app\. If the app is up to date, a file of your notes may be damaged, .* If they are on GitHub too, put it right there, then choose Sync now\.$/);
  assert.equal(cameWords(came("replay_failed"), "Sync now", NOTES), words);
  assert.equal(cameWords(came("replay_failed", "x"), "Sync now", NOTES), words);
  assert.ok(cameNeedsYou(came("replay_failed"), NOTES) && cameNeedsYou(came(null, "x"), NOTES));
  // Nor is anything unread where the host says nothing of it, as its answer comes from no compiler.
  for (const none of [{ not_sent: null }, { failed: "" }, {}] as unknown as Unsent[]) assert.deepEqual([cameNeedsYou(none, NOTES), cameWords(none, "Sync now", NOTES)], [false, ""]);
});

test("a sign-in needs the person, as does what can't be read; being offline does not", () => {
  for (const kind of ["token_refused", "no_token", "sign_in_ended", "not_kept", "not_for_repository", "repository_public", "damaged"]) assert.ok(cameNeedsYou(came(kind), NOTES), kind);
  for (const one of [null, "unanswered", came("unreachable"), came("sign_in_refused"), came("toString")] as const) assert.ok(!cameNeedsYou(one, NOTES));
});

test("the host's own kinds are worded in its words, before the package's", () => {
  const called: Called = { ...NOTES, kinds: { no_author: { says: "Say who you are first.", needsYou: true }, not_taken: { says: "Not taken." } } };
  assert.equal(cameWords(came("no_author"), "Sync now", called), "Say who you are first.");
  assert.equal(cameWords(came("no_author"), "", called), "Say who you are first.");
  assert.equal(cameWords(came("not_taken"), "Sync now", called), "Not taken.");
  assert.ok(cameNeedsYou(came("no_author"), called));
  // One of the package's said otherwise is as it was in the rest.
  const ended: Called = { ...NOTES, kinds: { sign_in_ended: { says: "Your sign-in has run out." }, disk: { says: "No room.", needsYou: true } } };
  assert.deepEqual([cameWords(came("sign_in_ended"), "", ended), signInEnded(came("sign_in_ended"), ended), cameNeedsYou(came("disk"), ended)], ["Your sign-in has run out.", true, true]);
  const its: Called = { ...NOTES, kinds: { replay_failed: { says: "Can’t be read." } } };
  for (const one of [came("replay_failed"), came(null, "x")]) assert.deepEqual([cameWords(one, "", its), cameNeedsYou(one, its)], ["Can’t be read.", true]);
});
