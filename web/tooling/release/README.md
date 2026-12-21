# Unsigned Web build comparison

STORY-041.01 E1: compare two production Vite builds from one reviewed checkout.
Run these commands at the repository root with Node 26 (CI and the frontend
image pin `26.13.1`) and npm. The existing `npm --prefix web ci --ignore-scripts`
step can populate the npm cache. The comparison itself runs offline and fails
if a required package is unavailable.

```sh
node --test web/tooling/release/inputs.test.mjs web/tooling/release/inventory.test.mjs
npm --prefix web --offline --ignore-scripts --silent run check:reproducible
```

In the `web` CI job, after the smoke-tested files have been copied, include
the exact distribution as a third comparison:

```sh
npm --prefix web --offline --ignore-scripts --silent run check:reproducible -- --compare-dist "$GITHUB_WORKSPACE/.tmp/k6-web/dist"
```

Each build stages the files from the frontend stage of
[`runtime/web/Dockerfile`](../../../runtime/web/Dockerfile): the two package
manifests, `index.html`, `tsconfig.json`, `vite.config.ts`,
`tooling/import-boundaries.ts` and `src/` (excluding `.env*`, `*.key`, `*.pem`).
Keep this list aligned with the Dockerfile and its context exclusions.
Source bytes are preserved. Staged file mtimes and `SOURCE_DATE_EPOCH` are
zero. The build uses production mode, UTC and the C locale. Each run has its
own temporary home, installation, Vite process, Vite cache and output. Only
the npm package cache is shared. Each `npm ci` includes development and
optional dependencies with lifecycle scripts disabled. The locked Vite CLI
runs `vite build` directly, with no inherited `VITE_*` or development proxy
values. Both temporary trees are removed after the check.

The comparison checks the full relative paths and original bytes of the inputs
and emitted files. It reports observed tool versions, input, lockfile and
inventory SHA-256 digests on stderr. On success stdout contains the unsigned
inventory. Keep any redirection outside the distribution. To inspect one
existing distribution or compare two distinct directories without building:

```sh
node web/tooling/release/inventory.mjs web/dist
node web/tooling/release/inventory.mjs first/dist second/dist
```

The only supported roots are `index.html` and `assets/`. Every regular asset
is included, including split chunks, styles, fonts and other binary files.
Links, special files, extra roots and incomplete trees fail. Each name must
already be in Unicode NFKC form. Names may use letters, numbers, combining
marks after the first character, underscores, hyphens and interior dots.
Windows device names and sibling names that differ only by case are rejected.
Records contain a `/`-separated relative path, byte length and lowercase
SHA-256 of the original bytes. Sort order is UTF-8 byte order of the complete
path. The digest covers compact UTF-8 JSON followed by one LF. No timestamp,
machine path or caller-supplied release metadata enters the inventory.

Use a private, quiescent workspace and trusted toolchain. This check establishes
byte equality for the observed builds. Release sequence authority, signing,
transparency-log inclusion, distribution and deployed verification require
separate approval and evidence.
