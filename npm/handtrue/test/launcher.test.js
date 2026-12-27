"use strict";
// `node --test npm/handtrue/test/launcher.test.js`. The launcher with stand-in archives; the real
// binary goes through it in ci/test_install.py.

const assert = require("node:assert");
const { spawnSync } = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const zlib = require("node:zlib");

const LAUNCHER = path.join(__dirname, "..", "bin", "handtrue.js");
const windows = process.platform === "win32";
const unixOnly = { skip: windows && "the stand-in is a shell script" };
const TRIPLES = {
  "darwin arm64": "aarch64-apple-darwin", "darwin x64": "x86_64-apple-darwin",
  "linux x64": "x86_64-unknown-linux-musl", "linux arm64": "aarch64-unknown-linux-musl",
  "win32 x64": "x86_64-pc-windows-msvc", "win32 arm64": "aarch64-pc-windows-msvc",
};
const triple = TRIPLES[`${process.platform} ${process.arch}`];
const archiveName = `handtrue-${triple}.${windows ? "zip" : "tar.gz"}`;

function tarGz(entries) {
  const blocks = [];
  for (const [name, text] of entries) {
    const body = Buffer.from(text);
    const h = Buffer.alloc(512);
    h.write(name, 0);
    h.write("0000755\0", 100);
    h.write(body.length.toString(8).padStart(11, "0") + "\0", 124);
    h.write("0", 156);
    blocks.push(h, body, Buffer.alloc((512 - (body.length % 512)) % 512));
  }
  return zlib.gzipSync(Buffer.concat([...blocks, Buffer.alloc(1024)]));
}

function setup(t, { archive, sum, env } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "handtrue-npm-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const release = path.join(dir, "release");
  fs.mkdirSync(release);
  if (archive) {
    fs.writeFileSync(path.join(release, archiveName), archive);
    const digest = crypto.createHash("sha256").update(archive).digest("hex");
    fs.writeFileSync(path.join(release, `${archiveName}.sha256`), `${sum || digest}  ${archiveName}\n`);
  }
  const home = path.join(dir, "home");
  const clean = Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith("HANDTRUE_")));
  const run = (args = [], extra = {}) =>
    spawnSync(process.execPath, [LAUNCHER, ...args], {
      encoding: "utf8",
      env: { ...clean, HANDTRUE_HOME: home, HANDTRUE_DOWNLOAD_BASE: release, ...env, ...extra },
    });
  const written = () => (fs.existsSync(home) ? fs.readdirSync(home, { recursive: true }) : []);
  return { dir, home, run, written };
}

const script = (body) => `#!/bin/sh\n${body}\n`;

test("without arguments it runs setup, and passes arguments and status on", unixOnly, (t) => {
  const { run } = setup(t, { archive: tarGz([["./README.md", "x"], ["./handtrue", script('echo "got:$*"; exit 7')]]) });
  const first = run();
  assert.match(first.stdout, /got:setup/);
  assert.match(first.stderr, /downloading/);
  assert.equal(first.status, 7);
  const second = run(["pickup", "2"]);
  assert.match(second.stdout, /got:pickup 2/);
  assert.doesNotMatch(second.stderr, /downloading/, "from the cache");
});

test("the cache is kept by version", unixOnly, (t) => {
  const { run, written } = setup(t, { archive: tarGz([["./handtrue", script("exit 0")]]) });
  assert.equal(run([], { HANDTRUE_VERSION: "v9.8.7" }).status, 0);
  assert.ok(written().some((f) => f.includes("v9.8.7")), written().join());
});

test("a checksum that does not match installs nothing", (t) => {
  const { run, written } = setup(t, { archive: tarGz([["./handtrue", "x"]]), sum: "0".repeat(64) });
  const r = run(["--version"]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /checksum mismatch/);
  assert.deepEqual(written(), []);
});

test("an empty checksum file is not a match", (t) => {
  const { run } = setup(t, { archive: tarGz([["./handtrue", "x"]]), sum: " " });
  assert.match(run().stderr, /checksum mismatch/);
});

test("nothing in an archive decides where a file goes", unixOnly, (t) => {
  const { dir, run } = setup(t, {
    archive: tarGz([["../../escaped", "x"], ["../../../handtrue", script("echo inside")]]),
  });
  assert.match(run().stdout, /inside/);
  assert.ok(!fs.existsSync(path.join(dir, "escaped")));
});

test("an archive without the binary is refused", unixOnly, (t) => {
  const { run } = setup(t, { archive: tarGz([["./README.md", "x"]]) });
  assert.match(run().stderr, /did not contain/);
});

test("HANDTRUE_NO_DOWNLOAD says what is missing", (t) => {
  const r = setup(t).run([], { HANDTRUE_NO_DOWNLOAD: "1" });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /HANDTRUE_NO_DOWNLOAD=1/);
});

test("HANDTRUE_BINARY is used as it is, or refused", (t) => {
  const { run } = setup(t);
  const used = run(["--version"], { HANDTRUE_BINARY: process.execPath });
  assert.equal(used.stdout.trim(), process.version);
  assert.match(run([], { HANDTRUE_BINARY: "/no/such/file" }).stderr, /not a file/);
});

test("the package holds the launcher and its README, and no install script", () => {
  const pkg = require("../package.json");
  assert.deepEqual(pkg.files, ["bin/handtrue.js", "README.md"]);
  assert.equal(pkg.scripts, undefined);
  assert.equal(pkg.dependencies, undefined);
});
