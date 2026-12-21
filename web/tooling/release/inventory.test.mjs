import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { linkSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import process from "node:process";
import test from "node:test";

// Full UTF-8 path order differs from both a directory-first walk and locale order.
const files = [
  ["assets/chunk.css", "a{}\r\n"],
  ["assets/chunk/lazy.js", "export default 1"],
  ["assets/main.js", "abc"],
  ["assets/z.woff2", Buffer.from([0, 0x80, 0xff])],
  ["assets/é.svg", "<svg/>"],
  // These two letters sort in the opposite order under UTF-16 code unit comparison.
  ["assets/\uFA0E.png", "bmp"],
  ["assets/\u{10000}.png", "supplementary"],
  ["index.html", "<html>\n"],
];

function fixture(t, entries = files, mtime = 10) {
  const root = mkdtempSync(join(tmpdir(), "web-assets-"));
  t.after(() => rmSync(root, { recursive: true }));
  for (const [path, bytes] of entries) {
    const file = join(root, path);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, bytes);
    utimesSync(file, mtime, mtime);
  }
  return root;
}

function run(...args) {
  return spawnSync(process.execPath, [join(import.meta.dirname, "inventory.mjs"), ...args]);
}

function refused(pattern, ...args) {
  const { status, stderr, stdout } = run(...args);
  assert.equal(status, 1);
  assert.match(stderr.toString(), pattern);
  assert.equal(stdout.length, 0, "a rejected inventory must emit no usable evidence");
}

test("E1: inventory hashes every byte and is independent of root, traversal order and mtimes", (t) => {
  const first = fixture(t);
  const second = fixture(t, files.toReversed(), 1_700_000_000);
  const expected = files.map(([path, bytes]) => ({
    path,
    size: Buffer.byteLength(bytes),
    sha256: createHash("sha256").update(bytes).digest("hex"),
  }));
  for (const args of [[first], [second], [first, second]]) {
    const { status, stdout, stderr } = run(...args);
    assert.equal(status, 0, stderr.toString());
    assert.deepEqual(stdout, Buffer.from(`${JSON.stringify(expected)}\n`));
  }
});

test("E1: comparison rejects missing, additional, renamed and one-byte-changed assets", (t) => {
  const first = fixture(t);
  const withoutChunk = files.filter(([path]) => path !== "assets/chunk/lazy.js");
  const second = fixture(t, withoutChunk);
  refused(/missing.*assets\/chunk\/lazy\.js/i, first, second);
  refused(/extra.*assets\/chunk\/lazy\.js/i, second, first);
  refused(/renamed\.js|lazy\.js/, first, fixture(t, [...withoutChunk, ["assets/renamed.js", files[1][1]]]));
  for (const [path, bytes] of [["assets/main.js", "abd"], ["assets/z.woff2", Buffer.from([0, 0x80, 0xfe])]]) {
    const changed = fixture(t);
    writeFileSync(join(changed, path), bytes);
    refused(/different bytes/i, first, changed);
  }
});

test("E1: only independent, complete Web roots with regular files are accepted", (t) => {
  const root = fixture(t);
  refused(/distinct/i, root, join(root, "."));
  refused(/directory/i, join(root, "index.html"));
  refused(/index\.html/, fixture(t, files.slice(0, -1)));
  refused(/assets/, fixture(t, [["index.html", "page"]]));
  refused(/empty/i, fixture(t, [...files.slice(0, -1), ["index.html", ""]]));
  const empty = fixture(t, [["index.html", "page"]]);
  mkdirSync(join(empty, "assets"));
  refused(/empty/i, empty);
  refused(/unsupported/i, fixture(t, [...files, ["other/file.js", "outside"]]));
  refused(/unsupported/i, fixture(t, [...files, ["app.js", "outside"]]));
  const linked = fixture(t);
  linkSync(join(linked, "index.html"), join(linked, "assets/alias.html"));
  refused(/link/i, linked);
  const container = fixture(t, []);
  const alias = join(container, "alias");
  symlinkSync(root, alias, "junction");
  refused(/link/i, alias);
  const linkedAssets = fixture(t, [["index.html", "page"]]);
  symlinkSync(join(root, "assets"), join(linkedAssets, "assets"), "junction");
  refused(/link/i, linkedAssets);
  const nested = fixture(t);
  symlinkSync(join(root, "assets"), join(nested, "assets/linked"), "junction");
  refused(/link/i, nested);
});

test("E1: caller release metadata cannot enter an unsigned inventory", (t) => {
  const root = fixture(t);
  for (const option of ["--sequence=1", "--sequence=-1", "--version=x", "--timestamp=now"]) {
    refused(/usage/i, root, option);
  }
});
