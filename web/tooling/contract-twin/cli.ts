import { startContractTwinServer } from "./server.ts";

function parsePort(argv: string[]): number {
  const index = argv.indexOf("--port");
  if (index >= 0) {
    const raw = argv[index + 1];
    const parsed = raw ? Number(raw) : Number.NaN;
    if (Number.isInteger(parsed) && parsed >= 0 && parsed <= 65_535) {
      return parsed;
    }
  }
  const envPort = process.env.AIFORALL_TWIN_PORT;
  if (envPort) {
    const parsed = Number(envPort);
    if (Number.isInteger(parsed) && parsed >= 0 && parsed <= 65_535) {
      return parsed;
    }
  }
  return 15_186;
}

const handle = await startContractTwinServer(parsePort(process.argv.slice(2)));
process.stdout.write(`Contract Twin listening on ${handle.baseUrl}\n`);

for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.once(signal, () => {
    void handle.close().finally(() => process.exit(0));
  });
}
