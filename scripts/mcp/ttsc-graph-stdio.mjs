import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const launcher = fileURLToPath(new URL("./node_modules/@ttsc/graph/lib/bin.js", import.meta.url));
const graph = spawn(process.execPath, [launcher, ...process.argv.slice(2)], {
  stdio: ["pipe", "pipe", "inherit"],
  windowsHide: true,
});

graph.on("exit", (code) => {
  process.stdin.pause();
  process.exitCode = code ?? 1;
});
graph.stdin.on("error", (error) => {
  if (error.code !== "EPIPE") throw error;
});
process.stdin.pipe(graph.stdin);

for await (const line of createInterface({ input: graph.stdout, crlfDelay: Infinity })) {
  const message = JSON.parse(line);
  const tool = message.result?.tools?.find(({ name }) => name === "inspect_typescript_graph");
  let output = line;
  if (tool?.outputSchema) {
    // 1MCP 0.37 uses Ajv's removeAdditional when trying each output union variant.
    // Advertise open objects so a nonmatching variant cannot erase another's fields.
    // Keep required fields, types, the input schema, and all actual replies intact.
    tool.outputSchema = JSON.parse(JSON.stringify(tool.outputSchema, (key, value) =>
      key === "additionalProperties" && value === false ? undefined : value,
    ));
    output = JSON.stringify(message);
  }
  if (!process.stdout.write(`${output}\n`)) {
    await once(process.stdout, "drain");
  }
}
