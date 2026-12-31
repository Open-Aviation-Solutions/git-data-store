// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What is published, and at what version. Run once the package is built (`npm run check`).

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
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
  const [crate, ui, ...others] = publishing("release.yml");
  assert.equal(others.length, 0);
  // Nor can either publish what the other does: each registry accepts only its own environment.
  assert.deepEqual([crate, ui].map((job) => /^    environment: (.*)$/m.exec(job)?.[1]), ["release", "npm"]);
  assert.deepEqual(crate.match(/\bmake [\w-]+/g), ["make check-crate"]);
  assert.doesNotMatch(crate, /\bnpm\b|\bnpx\b|setup-node/);
  const run = execFileSync("make", ["--dry-run", "check-crate"], { cwd: fileURLToPath(new URL("../..", import.meta.url)), encoding: "utf8" });
  assert.match(run, /cargo test/);
  assert.doesNotMatch(run, /\bnpm\b|\bnode\b/);
  // Nor can a file of `web/` hold it up: not by its licence header, nor by what it has of the crate.
  assert.match(run, /git ls-files -z -- ':!web'/);
  for (const [line] of run.matchAll(/.*cargo test.*/g)) assert.match(line, /^CRATE_ALONE=1 /);
  // The package's takes what another job built, and nothing of the repository.
  assert.doesNotMatch(ui, /checkout|\bmake\b|npm (ci|install|run|test)|\bnpx\b/);
  assert.match(ui, /npm publish [^\n]*\.tgz/);
});

test("a release publishes the package only where npm has it, and not at this version", () => {
  const job = read("../.github/workflows/release.yml").split("\n  ui-version:\n")[1];
  const step = /^        run: \|\n((?: {10}.*\n)+)/m.exec(job)![1].replace(/^ {10}/gm, "");
  // npm, answering with a status and a body, or not at all.
  const curl = 'curl() { echo asked >&2; [ -n "$STATUS" ] || return 6; while [ "$1" != -o ]; do shift; done; printf %s "$BODY" > "$2"; printf %s "$STATUS"; }\n';
  const ran = (isPrivate: boolean, STATUS: string, BODY = "") => {
    const at = mkdtempSync(join(tmpdir(), "release-"));
    try {
      mkdirSync(join(at, "web"));
      writeFileSync(join(at, "web/package.json"), JSON.stringify({ name, version: "1.2.3", ...(isPrivate && { private: true }) }));
      writeFileSync(join(at, "output"), "");
      const { status, stderr } = spawnSync("bash", ["-e", "-c", curl + step], { cwd: at, encoding: "utf8", env: { PATH: process.env.PATH, RUNNER_TEMP: at, GITHUB_OUTPUT: join(at, "output"), STATUS, BODY } });
      return [status === 0, readFileSync(join(at, "output"), "utf8"), stderr.includes("asked")];
    } finally {
      rmSync(at, { recursive: true });
    }
  };
  const has = (version: string) => JSON.stringify({ versions: { [version]: {} } });
  assert.deepEqual(ran(true, ""), [true, "", false], "private: npm is not even asked");
  assert.deepEqual(ran(false, "404", '{"error":"Not found"}'), [true, "", true], "not on npm at all: the first is by hand");
  assert.deepEqual(ran(false, "200", has("1.2.2")), [true, "missing=1.2.3\n", true], "there at an older version");
  assert.deepEqual(ran(false, "200", has("1.2.3")), [true, "", true], "there at this version");
  for (const [status, body] of [["503", ""], ["", ""], ["200", "<html>"]]) assert.deepEqual(ran(false, status, body), [false, "", true], `no answer: ${status} ${body}`);
});
