import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { build, createServer } from "vite";
import { expect, test } from "vitest";
import { importBoundaries } from "./import-boundaries";

async function fixture(run: (root: string, write: (path: string, code: string) => Promise<void>) => Promise<void>) {
  const root = await mkdtemp(join(tmpdir(), "web-boundaries-"));
  async function write(path: string, code: string) {
    const file = join(root, path);
    await mkdir(dirname(file), { recursive: true });
    await writeFile(file, code);
  }
  try {
    await write("index.html", '<script type="module" src="/src/app/main.ts"></script>');
    await write("src/app/main.ts", 'import { value } from "../features/first/model"; console.log(value);');
    await write("src/features/first/model.ts", 'export { value } from "../../shared/value";');
    await write("src/features/second/model.ts", "export const second = 2;");
    await write("src/shared/value.ts", "export const value = 1;");
    await run(root, write);
  } finally {
    await rm(root, { force: true, recursive: true });
  }
}

test("the production build rejects a cross-feature re-export in an unmounted module", async () => {
  await fixture(async (root, write) => {
    const buildApp = () => build({
      root, configFile: false, logLevel: "silent", plugins: [importBoundaries()],
      build: { write: false },
    });
    await expect(buildApp()).resolves.toBeDefined();
    await write("src/features/first/unmounted.ts", 'export { second } from "../second/model";');
    await expect(buildApp()).rejects.toThrow(
      "src/features/first/unmounted.ts:1 cannot import src/features/second/model.ts",
    );
    await write("src/app/options.d.ts", "export interface Options { enabled: boolean }");
    await write("src/features/first/unmounted.ts", 'export type Settings = import("../../app/options").Options;');
    await expect(buildApp()).rejects.toThrow(
      "src/features/first/unmounted.ts:1 cannot import src/app/options.d.ts",
    );
  });
});

test("the dev transform rejects illegal imports through an alias and recovers when fixed", async () => {
  await fixture(async (root, write) => {
    const server = await createServer({
      root, configFile: false, logLevel: "silent", plugins: [importBoundaries()],
      resolve: { alias: { "@features": join(root, "src/features") } },
      server: { middlewareMode: true, ws: false, watch: null },
    });
    const file = "src/shared/value.ts";
    async function transform(code: string) {
      await write(file, code);
      server.environments.client.moduleGraph.invalidateAll();
      return server.transformRequest(`/${file}`);
    }
    try {
      await expect(transform('export const value = import("@features/second/model");')).rejects
        .toThrow("src/shared/value.ts:1 cannot import src/features/second/model.ts");
      const fixed = await transform("export const value = 1;");
      expect(fixed?.code).toContain("value = 1");
    } finally {
      await server.close();
    }
  });
});
