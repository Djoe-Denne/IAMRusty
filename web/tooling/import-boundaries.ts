import { globSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { isAbsolute, relative, resolve } from "node:path";
import ts from "typescript";
import { normalizePath, type Plugin } from "vite";

type ResolveImport = (specifier: string, importer: string) => Promise<{ id: string } | null>;

const sourceExtension = /\.[cm]?[jt]sx?$/;

function sourcePath(root: string, id: string): string | undefined {
  const [file] = id.split("?", 1);
  if (!file || !isAbsolute(file)) return;
  const path = normalizePath(relative(root, file));
  return path.startsWith("src/") && sourceExtension.test(path) ? path : undefined;
}

function canImport(from: string, to: string): boolean {
  const [, layer, feature] = from.split("/");
  if (layer === "shared") return to.startsWith("src/shared/");
  if (layer === "features" && feature) {
    return to.startsWith("src/shared/") || to.startsWith(`src/features/${feature}/`);
  }
  return true;
}

function importSpecifiers(source: ts.SourceFile): ts.StringLiteralLike[] {
  const imports: ts.StringLiteralLike[] = [];
  function visit(node: ts.Node) {
    let specifier: ts.Node | undefined;
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) {
      specifier = node.moduleSpecifier;
    } else if (ts.isImportTypeNode(node) && ts.isLiteralTypeNode(node.argument)) {
      specifier = node.argument.literal;
    } else if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) {
      [specifier] = node.arguments;
    }
    if (specifier && ts.isStringLiteralLike(specifier)) imports.push(specifier);
    ts.forEachChild(node, visit);
  }
  visit(source);
  return imports;
}

export function importBoundaries(): Plugin {
  let root: string;
  let compilerOptions: ts.CompilerOptions = {};

  async function check(code: string, id: string, resolveImport: ResolveImport): Promise<void> {
    const from = sourcePath(root, id);
    if (!from || (!from.startsWith("src/shared/") && !from.startsWith("src/features/"))) return;

    const source = ts.createSourceFile(from, code, ts.ScriptTarget.Latest);
    for (const specifier of importSpecifiers(source)) {
      const viteModule = await resolveImport(specifier.text, id);
      // Vite can omit declarations used only by TypeScript.
      const target = viteModule?.id ?? ts.resolveModuleName(specifier.text, id, compilerOptions, ts.sys)
        .resolvedModule?.resolvedFileName;
      const to = target && sourcePath(root, target);
      if (to && !canImport(from, to)) {
        const { line } = source.getLineAndCharacterOfPosition(specifier.getStart(source));
        throw new Error(`Web import boundary: ${from}:${String(line + 1)} cannot import ${to}`);
      }
    }
  }

  return {
    name: "aiforall-import-boundaries",
    enforce: "pre",
    configResolved(config) {
      root = config.root;
      const path = resolve(root, "tsconfig.json");
      if (ts.sys.fileExists(path)) {
        compilerOptions = ts.getParsedCommandLineOfConfigFile(path, {}, {
          ...ts.sys,
          onUnRecoverableConfigFileDiagnostic(diagnostic) {
            throw new Error(ts.flattenDiagnosticMessageText(diagnostic.messageText, "\n"));
          },
        })?.options ?? {};
      }
    },
    async buildStart() {
      if (this.environment.mode !== "build") return;
      for (const path of globSync("src/**/*", { cwd: root })) {
        if (!sourceExtension.test(path)) continue;
        const id = resolve(root, path);
        this.addWatchFile(id);
        await check(await readFile(id, "utf8"), id, (specifier, importer) => this.resolve(specifier, importer));
      }
    },
    async transform(code, id) {
      if (this.environment.mode !== "dev") return;
      await check(code, id, (specifier, importer) => this.resolve(specifier, importer));
    },
  };
}
