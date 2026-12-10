# TypeScript graph MCP

OpenCode, Cursor, and Codex share `ttsc-graph` through the oodhive 1MCP proxy
at `http://127.0.0.1:3062/mcp?tags=ttsc-graph`. The graph covers the canonical
checkout's `web/tsconfig.json`. It does not cover unmerged changes in another
worktree.

## Provision the local backend

Install the frontend dependencies from the existing `web/package-lock.json`
with `npm ci --ignore-scripts` in `web/`. From the repository root, install the
MCP dependencies and launcher in the project's 1MCP configuration directory:

```powershell
$prefix = "$HOME/.config/1mcp/projects/aiforall/ttsc-graph"
npm install --prefix $prefix --ignore-scripts --save-exact @ttsc/graph@0.39.6 ttsc@0.39.6 typescript@7.0.2
Copy-Item scripts/mcp/ttsc-graph-stdio.mjs "$prefix/ttsc-graph-stdio.mjs"
```

In the project-specific `~/.config/1mcp/projects/aiforall/mcp.json`, add
`mcpServers.ttsc-graph` with these settings:

- `type`: `stdio`
- `command`: the absolute path to Node.js (at least 22.15)
- `args`: the absolute path to `$prefix/ttsc-graph-stdio.mjs`, followed by
  `--tsconfig` and `tsconfig.json`
- `cwd`: the absolute path to the canonical checkout's `web/`
- `tags`: `["ttsc-graph"]`

Keep the platform optional dependencies enabled so the matching native binary is
installed. Use the default launcher without `--runExternalCode`. See the
[upstream setup guide](https://ttsc.dev/docs/setup/graph).

The launcher adapts the graph's advertised output schema for 1MCP 0.37.
1MCP's Ajv configuration can [remove fields while testing a union branch](https://ajv.js.org/guide/modifying-data.html#unexpected-results-when-using-removeadditional-with-anyof-oneof).
The adapter permits extra output properties from this tool only, retaining the
input schema, required output fields and types, and the original tool responses.

## Verify the route

List the tools through the tagged endpoint and call `inspect_typescript_graph`
with a `lookup` for a known frontend declaration, such as `getJson`. Expect the
result to identify `src/shared/api/getJson.ts` relative to the graph root. A
healthy proxy alone does not establish that the graph is usable.
