// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The package's browser tests, in `browser-tests/`: none yet. How many there may
// be, and which run at a release only (`@release`): `tests/browser-tests.test.ts`.

import { defineConfig, devices } from "@playwright/test";

export default defineConfig({
  testDir: "browser-tests",
  outputDir: "test-results",
  // Always: a `test.only` left in would cut the run to that one test, and pass.
  forbidOnly: true,
  // None: a test passed on a second try would hide a change that makes it fail now and then.
  retries: 0,
  reporter: "list",
  use: { ...devices["Desktop Chrome"] },
});
