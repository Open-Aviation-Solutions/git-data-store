// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// How many browser tests there may be, as each costs seconds before it checks
// anything. The number is the owner's (ADR 0002), and is never raised to fit a
// new one: `INSTRUCTIONS.md` says what is a browser test, and what isn't.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

/** Every one, those tagged `@release` included. */
const LIMIT = 8;

test(`there are no more than ${LIMIT} browser tests`, () => {
  // As Playwright lists them, each case of a loop counted. It lists none as none.
  const cli = ["node_modules/@playwright/test/cli.js", "test", "--list", "--pass-with-no-tests"];
  const list = execFileSync(process.execPath, cli, { cwd: fileURLToPath(new URL("..", import.meta.url)), encoding: "utf8" });
  const count = Number(/^Total: (\d+) tests? in/m.exec(list)![1]);
  assert.ok(count <= LIMIT, `${count} browser tests, over the limit of ${LIMIT}: check it in a Node test`);
});
