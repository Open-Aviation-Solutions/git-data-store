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

/** A job's step of the release's, run in bash with `curl` and `npm` made up, and `git` where there are `TAGS`: whether it passed, what it put out, and what it asked and did. `before` is run first. */
const ran = (job: string, env: Record<string, string>, { isPrivate = false, before = "" } = {}) => {
  const step = /^        run: \|\n((?: {10}.*\n)+)/m.exec(read("../.github/workflows/release.yml").split(`\n  ${job}:\n`)[1])![1].replace(/^ {10}/gm, "");
  // npm answers for the version with `ONE`, a status and a body, and for the package with `ALL`; or, where that is empty, not at all.
  const madeUp = `curl() { for url; do :; done; case "$url" in */1.2.3) echo version >> did; answer=$ONE ;; *) echo package >> did; answer=$ALL ;; esac
    [ -n "$answer" ] || return 6; while [ "$1" != -o ]; do shift; done; printf %s "\${answer#* }" > "$2"; printf %s "\${answer%% *}"; }
    npm() { echo "npm $1" >> did; return "\${REFUSED:-0}"; }
    [ -z "\${TAGS+x}" ] || git() { if [ "$1" = ls-remote ]; then printf "$TAGS"; else echo "git $*" >> did; fi; }\n`;
  const at = mkdtempSync(join(tmpdir(), "release-"));
  try {
    mkdirSync(join(at, "web"));
    writeFileSync(join(at, "web/package.json"), JSON.stringify({ name, version: "1.2.3", ...(isPrivate && { private: true }) }));
    for (const file of ["output", "did"]) writeFileSync(join(at, file), "");
    const { status } = spawnSync("bash", ["-e", "-c", before + madeUp + step], { cwd: at, env: { PATH: process.env.PATH, RUNNER_TEMP: at, GITHUB_OUTPUT: join(at, "output"), GITHUB_SHA: "this", ...env } });
    return [status === 0, ...["output", "did"].map((file) => readFileSync(join(at, file), "utf8").trim().replaceAll("\n", ", "))];
  } finally {
    rmSync(at, { recursive: true });
  }
};

const NO_JQ = spawnSync("jq", ["--version"]).error && "jq is not installed, and the release's steps need it";

test("a release publishes the package only where npm has it, and not at this version", () => {
  assert.ok(!NO_JQ, NO_JQ);
  const there = '200 {"version":"1.2.3"}';
  assert.deepEqual(ran("ui-version", {}, { isPrivate: true }), [true, "", ""], "private: npm is not even asked");
  assert.deepEqual(ran("ui-version", { ONE: "404 ", ALL: "404 " }), [true, "", "version, package"], "not on npm at all: the first is by hand");
  assert.deepEqual(ran("ui-version", { ONE: "404 ", ALL: "200 {}", TAGS: "", CRATE_MISSING: "the-crate" }), [true, "missing=1.2.3", "version, package"], "there at another version");
  // Whatever a cache says of the package.
  assert.deepEqual(ran("ui-version", { ONE: there, ALL: "200 {}" }), [true, "", "version"], "there at this version");
  for (const ONE of ["503 ", "", "200 <html>", "200 {}"]) assert.deepEqual(ran("ui-version", { ONE, ALL: "200 {}" }), [false, "", "version"], `no answer for the version: ${ONE}`);
  for (const ALL of ["503 ", ""]) assert.deepEqual(ran("ui-version", { ONE: "404 ", ALL }), [false, "", "version, package"], `no answer for the package: ${ALL}`);
});

test("a release publishes the package only where it reads what the crate on crates.io has", () => {
  assert.ok(!NO_JQ, NO_JQ);
  // The crate is at 1.2.4, a patch after the package's minor. The checkout holds one commit and no tag, as the workflow's does.
  const releases = (reads: string, tag: string, CRATE_MISSING = "") => {
    const before = `{ git init -q main; cd main; git config user.name a; git config user.email a@example.org; mkdir -p web/tests
      echo as-released > web/tests/from-the-crate.json; git add .; git commit -qm released; ${tag}
      echo ${reads} > web/tests/from-the-crate.json; echo more > more; git add .; git commit -qm now
      cd ..; mv web package; git clone -q --depth 1 --no-tags "file://$PWD/main" .checkout; mv .checkout/.git .checkout/web .; mv package/* web; } > /dev/null 2>&1\n`;
    return ran("ui-version", { ONE: "404 ", ALL: "200 {}", CRATE: "1.2.4", CRATE_MISSING }, { before }).slice(0, 2);
  };
  const [published, stopped] = [[true, "missing=1.2.3"], [false, ""]];
  assert.deepEqual(releases("as-released", "git tag v1.2.4"), published, "the same since");
  assert.deepEqual(releases("as-released", "git tag -a v1.2.4 -m annotated"), published, "the same since an annotated tag");
  assert.deepEqual(releases("changed", "git tag v1.2.4"), stopped, "changed since");
  assert.deepEqual(releases("changed", "git tag v1.2.4", "the-crate"), stopped, "changed since, in the re-run of an old run");
  assert.deepEqual(releases("changed", "git tag v1.2.3", "the-crate"), published, "this run releases the crate, so its tag isn't there yet");
  assert.deepEqual(releases("as-released", "git tag v1.2.3"), stopped, "the crate is out, and its tag was never made");
});

test("a run tags the version only where that was published from its commit", () => {
  assert.ok(!NO_JQ, NO_JQ);
  const publish = (ONE: string, REFUSED = "0") => ran("ui-publish", { VERSION: "1.2.3", ONE, REFUSED });
  assert.deepEqual(publish("404 "), [true, "published=true", "version, npm publish"], "published by this run");
  assert.deepEqual(publish("404 ", "1"), [false, "", "version, npm publish"], "refused by npm");
  assert.deepEqual(publish('200 {"version":"1.2.3","gitHead":"this"}'), [true, "published=true", "version"], "re-run, once published");
  for (const other of ['{"version":"1.2.3","gitHead":"other"}', '{"version":"1.2.3"}']) assert.deepEqual(publish(`200 ${other}`), [true, "", "version"], `published by another run: ${other}`);
  for (const none of ["503 ", "", "200 ", "200 <html>", "200 {}"]) assert.deepEqual(publish(none), [false, "", "version"], `no answer: ${none}`);

  const tag = (TAGS: string) => ran("ui-tag", { TAG: "v", TAGS });
  assert.deepEqual(tag(""), [true, "", "git push origin this:refs/tags/v"]);
  assert.deepEqual(tag("this\\trefs/tags/v\\n"), [true, "", ""], "there already");
  assert.deepEqual(tag("object\\trefs/tags/v\\nthis\\trefs/tags/v^{}\\n"), [true, "", ""], "there already, annotated");
  assert.deepEqual(tag("other\\trefs/tags/v\\n"), [false, "", ""], "names another commit");
});
