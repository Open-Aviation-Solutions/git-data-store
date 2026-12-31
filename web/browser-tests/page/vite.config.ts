// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { fileURLToPath } from "node:url";

import { defineConfig } from "vite";

/** The port the page is served at, for the browser tests alone: a free one, which `playwright.config.ts` finds for each run. */
export const PORT = Number(process.env.GDS_PAGE_PORT);

export default defineConfig({
  root: fileURLToPath(new URL(".", import.meta.url)),
  build: { outDir: "../../test-results/page", emptyOutDir: true, chunkSizeWarningLimit: 2000 },
  preview: { port: PORT, strictPort: true, host: "127.0.0.1" },
});
