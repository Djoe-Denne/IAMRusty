import { Buffer } from "node:buffer";
import { createHash } from "node:crypto";
import { lstatSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import process from "node:process";

export function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

// Reject aliases instead of rewriting a name and then hashing a different path.
export function checkNames(names) {
  const seen = new Set();
  for (const name of names) {
    const key = name.toUpperCase();
    if (!/^[\p{L}\p{N}_-][\p{L}\p{M}\p{N}_.-]*$/u.test(name) ||
        name.endsWith(".") || name.normalize("NFKC") !== name ||
        /^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|$)/u.test(key) || seen.has(key)) {
      throw new Error(`Ambiguous path component: ${JSON.stringify(name)}`);
    }
    seen.add(key);
  }
}

function entry(path) {
  const stat = lstatSync(path);
  if (stat.isSymbolicLink()) throw new Error(`Unexpected link: ${path}`);
  return stat;
}

export function requireDirectory(path) {
  const dir = resolve(path);
  if (dirname(dir) !== dir) requireDirectory(dirname(dir));
  if (!entry(dir).isDirectory()) throw new Error(`Expected a directory: ${dir}`);
}

export function readRegular(root, path) {
  const file = join(root, path);
  const stat = entry(file);
  if (!stat.isFile()) throw new Error(`Expected a regular file: ${path}`);
  if (stat.nlink !== 1) throw new Error(`Unexpected hard link: ${path}`);
  return { path, bytes: readFileSync(file) };
}

export function readTree(root, directory, omit = () => false) {
  requireDirectory(join(root, directory));
  function visit(prefix) {
    const names = readdirSync(join(root, prefix)).filter((name) => !omit(name));
    checkNames(names);
    return names.flatMap((name) => {
      const path = `${prefix}/${name}`;
      return entry(join(root, path)).isDirectory() ? visit(path) : [readRegular(root, path)];
    });
  }
  return visit(directory);
}

export function ordered(files) {
  return files.sort((a, b) => Buffer.compare(Buffer.from(a.path), Buffer.from(b.path)));
}

export function readAssets(root) {
  requireDirectory(root);
  const names = readdirSync(root);
  if (!names.includes("index.html")) throw new Error("Missing index.html");
  if (!names.includes("assets")) throw new Error("Missing assets directory");
  if (names.length !== 2) throw new Error("Unsupported Web distribution root entry");
  const index = readRegular(root, "index.html");
  const assets = readTree(root, "assets");
  if (!index.bytes.length || !assets.length) throw new Error("Empty index.html or assets");
  return ordered([index, ...assets]);
}

export function inventory(files) {
  const rows = files.map(({ path, bytes }) => ({ path, size: bytes.length, sha256: sha256(bytes) }));
  return `${JSON.stringify(rows)}\n`;
}

export function compareFiles(expected, actual) {
  const remaining = new Map(actual.map(({ path, bytes }) => [path, bytes]));
  for (const { path, bytes } of expected) {
    if (!remaining.has(path)) throw new Error(`Missing file: ${path}`);
    if (!bytes.equals(remaining.get(path))) throw new Error(`Different bytes: ${path}`);
    remaining.delete(path);
  }
  if (remaining.size) throw new Error(`Extra file: ${remaining.keys().next().value}`);
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  if (args.length < 1 || args.length > 2 || args.some((arg) => !arg || arg.startsWith("-"))) {
    throw new Error("Usage: node inventory.mjs <dist> [other-dist]");
  }
  const [first, second] = args;
  const assets = readAssets(first);
  if (second) {
    const other = readAssets(second);
    const a = lstatSync(first, { bigint: true });
    const b = lstatSync(second, { bigint: true });
    if (a.dev === b.dev && a.ino === b.ino) throw new Error("Expected distinct directories");
    compareFiles(assets, other);
  }
  process.stdout.write(inventory(assets));
}
