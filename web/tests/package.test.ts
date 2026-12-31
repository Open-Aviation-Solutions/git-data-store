// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What is published, and at what version. Run once the package is built (`npm run check`).

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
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
  const built = readdirSync(new URL("../src/", import.meta.url)).flatMap((source) => (source.endsWith(".css") ? [`dist/${source}`] : [".js", ".d.ts"].map((ending) => `dist/${source.replace(/\.ts$/, ending)}`)));
  assert.deepEqual(files.sort(), [...built, "LICENSE", "README.md", "package.json"].sort());
  assert.equal(read("LICENSE"), read("../LICENSE"));
});

test("an application takes it by its name", async () => {
  assert.equal(typeof (await import(name)).syncIcon, "function");
  // Its version too, which an application's own test holds to its crate's (ADR 0002).
  assert.equal(createRequire(import.meta.url)(`${name}/package.json`).version, version);
});

test("the README names each of Ionic's elements and icons that an application is to define", () => {
  const readme = read("README.md");
  const elements = /const ELEMENTS = \[(.*)\]/.exec(read("src/sync-icons.ts"))![1].match(/ion-[a-z]+/g)!;
  const icons = read("src/icon.ts").match(/(?<=")(cloud|sync)-[a-z-]*outline(?=")/g)!;
  assert.deepEqual([elements.length, new Set(icons).size], [5, 6]);
  for (const name of [...elements, ...icons, "alert-circle"]) assert.ok(readme.includes(`\`${name}\``), name);
});

test("the package’s own styles hide all that it hides, whatever the application’s, and Ionic’s, which give the bar a `display` by a class", () => {
  const hiding = /([^{}]*)\{\s*display: none;\s*\}/.exec(read("src/sync-icons.css").replace(/\/\*.*?\*\//gs, ""))![1].split(",").map((one) => one.trim());
  assert.deepEqual(hiding, ["ion-buttons.gds-sync-bar[hidden]", ".gds-sync-badge[hidden]", ".gds-sync-mark[hidden]", ".gds-sync-says ion-button[hidden]"]);
  const source = read("src/sync-icons.ts");
  // The bar, the badge, the mark and the popover's button: another is to be there too.
  assert.equal(source.match(/\bhidden\b(?:\]|: ""| = (?!\[))/g)!.length, 5);
  assert.match(source, /make\("ion-buttons", \{ class: "gds-sync-bar"/);
});

/** The jobs of a workflow that may ask for a token to publish with, and what each runs. */
const publishing = (workflow: string) => {
  const jobs = read(`../.github/workflows/${workflow}`).split("\njobs:\n")[1].split(/^(?=  [\w-]+:$)/m);
  return jobs.filter((job) => /^      id-token: write$/m.test(job)).map((job) => job.replace(/^\s*#.*$/gm, ""));
};

test("a job that can publish runs no code of an npm package", () => {
  const [crate, ...others] = publishing("release.yml");
  assert.equal(others.length, 0);
  assert.deepEqual(crate.match(/\bmake [\w-]+/g), ["make check-crate"]);
  assert.doesNotMatch(crate, /\bnpm\b|\bnpx\b|setup-node/);
  const run = execFileSync("make", ["--dry-run", "check-crate"], { cwd: fileURLToPath(new URL("../..", import.meta.url)), encoding: "utf8" });
  assert.match(run, /cargo test/);
  assert.doesNotMatch(run, /\bnpm\b|\bnode\b/);
  // Nor can a file of `web/` hold it up: not by its licence header, nor by what it has of the crate.
  assert.match(run, /git ls-files -z -- ':!web'/);
  for (const [line] of run.matchAll(/.*cargo test.*/g)) assert.match(line, /^CRATE_ALONE=1 /);
  // The package's takes what another job built, and nothing of the repository.
  const ui = publishing("publish-ui.yml");
  assert.equal(ui.length, 1);
  assert.doesNotMatch(ui[0], /checkout|\bmake\b|npm (ci|install|run|test)|\bnpx\b/);
  assert.match(ui[0], /npm publish [^\n]*\.tgz/);
});
