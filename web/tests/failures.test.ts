// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Why a sync came to nothing, in words.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { cameNeedsYou, cameWords, type Called, type Sent } from "../src/index.ts";
import { BOOK, NOTES } from "./made-up-host.ts";

const came = (kind: string | null, failed: string | null = null): Sent => ({ not_sent: kind ? { kind, why: "x" } : null, failed });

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
  assert.ok(cameNeedsYou(came("replay_failed"), NOTES) && cameNeedsYou(came(null, ""), NOTES));
});

test("a sign-in needs the person, as does what can't be read; being offline does not", () => {
  for (const kind of ["token_refused", "no_token", "sign_in_ended", "not_kept", "not_for_repository", "repository_public"]) assert.ok(cameNeedsYou(came(kind), NOTES), kind);
  for (const one of [null, "unanswered", came("unreachable"), came("sign_in_refused"), came("toString")] as const) assert.ok(!cameNeedsYou(one, NOTES));
});

test("the host's own kinds are worded in its words, before the package's", () => {
  const called: Called = { ...NOTES, kinds: { no_author: { says: "Say who you are first.", needsYou: true }, not_taken: { says: "Not taken." } } };
  assert.equal(cameWords(came("no_author"), "Sync now", called), "Say who you are first.");
  assert.equal(cameWords(came("no_author"), "", called), "Say who you are first.");
  assert.equal(cameWords(came("not_taken"), "Sync now", called), "Not taken.");
  assert.ok(cameNeedsYou(came("no_author"), called));
});

test("no words of the package's name an application, what its records are, or how they are synced", () => {
  // Every string and template in its source, the comments and the imports taken out.
  const sources = readdirSync(new URL("../src/", import.meta.url)).map((name) => readFileSync(new URL(`../src/${name}`, import.meta.url), "utf8"));
  const code = sources.join("\n").replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "").replace(/ from "[^"]*"/g, "");
  const words = (code.match(/"(?:[^"\\\n]|\\.)*"|`(?:[^`\\]|\\.)*`/g) ?? []).map((one) => one.replace(/\$\{[^}]*\}/g, "…")).filter((one) => /\s/.test(one));
  assert.ok(words.length > 50, "the words were found");
  const unsaid = /\b(send\w*|sent|push\w*|fetch\w*|commit\w*|repositor\w+|git|back(ed|ing)? up|browser|records?|logbooks?|checklists?|train\w*|pilots?|instructors?|flights?|lessons?)\b/i;
  assert.deepEqual(words.filter((one) => unsaid.test(one)), []);
});
