// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The package's browser tests, in `browser-tests/`, over a page of its own
// (`browser-tests/page/`). How many there may be, and which run at a release
// only (`@release`): `tests/browser-tests.test.ts`.

import { defineConfig, devices } from "@playwright/test";

import { PORT } from "./browser-tests/page/vite.config.ts";

const [vite, page] = ["node_modules/.bin/vite", "browser-tests/page"];

export default defineConfig({
  testDir: "browser-tests",
  outputDir: "test-results/tests",
  // Always: a `test.only` left in would cut the run to that one test, and pass.
  forbidOnly: true,
  // None: a test passed on a second try would hide a change that makes it fail now and then.
  retries: 0,
  reporter: "list",
  use: { ...devices["Desktop Chrome"], baseURL: `http://127.0.0.1:${PORT}/` },
  webServer: { command: `${vite} build ${page} -c ${page}/vite.config.ts --logLevel warn && exec ${vite} preview ${page} -c ${page}/vite.config.ts`, port: PORT, reuseExistingServer: false },
});
