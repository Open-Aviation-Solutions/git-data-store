// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What is published, and at what version. Run once the package is built (`npm run check`).

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const read = (path: string) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const { name, version } = JSON.parse(read("package.json")) as { name: string; version: string };

test("the package and the crate share their major and minor version", () => {
  const crate = /^\[workspace\.package\]\nversion = "(\d+\.\d+)\.\d+"$/m.exec(read("../Cargo.toml"));
  assert.equal(/^(\d+\.\d+)\.\d+$/.exec(version)?.[1], crate![1], "bump `version` in web/package.json with the crate's (INSTRUCTIONS.md, Releasing)");
  assert.equal(JSON.parse(read("package-lock.json")).version, version);
});

test("it would be published as its built modules and their types, with the licence and the README", () => {
  const packed = execFileSync("npm", ["pack", "--dry-run", "--json"], { cwd: fileURLToPath(new URL("..", import.meta.url)), encoding: "utf8" });
  const files = (JSON.parse(packed) as { files: { path: string }[] }[])[0].files.map(({ path }) => path);
  const built = readdirSync(new URL("../src/", import.meta.url)).flatMap((source) => [".js", ".d.ts"].map((ending) => `dist/${source.replace(/\.ts$/, ending)}`));
  assert.deepEqual(files.sort(), [...built, "LICENSE", "README.md", "package.json"].sort());
  assert.equal(read("LICENSE"), read("../LICENSE"));
});

test("an application takes it by its name", async () => {
  assert.equal(typeof (await import(name)).syncIcon, "function");
});
