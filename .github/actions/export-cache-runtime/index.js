const fs = require("node:fs");
const crypto = require("node:crypto");
const { spawnSync } = require("node:child_process");

function exportVariable(name, value) {
  const delimiter = `cache_${crypto.randomUUID()}`;
  fs.appendFileSync(process.env.GITHUB_ENV, `${name}<<${delimiter}\n${value}\n${delimiter}\n`);
}

function disableRemoteCache(reason) {
  // sccache 0.19.0 enables GHA whenever a non-empty VERSION is present,
  // even if ENABLED is false. Clear both to actually select the local backend.
  exportVariable("SCCACHE_GHA_VERSION", "");
  exportVariable("SCCACHE_GHA_ENABLED", "false");
  process.stdout.write(`${reason}; local compilation remains enabled.\n`);
}

// Keep runner-issued ACTIONS_RUNTIME_TOKEN strictly confined to the sccache
// daemon process environment. Never write it into GITHUB_ENV where untrusted
// build.rs scripts, proc-macros, or test binaries could read it.
const resultsUrl = process.env.ACTIONS_RESULTS_URL || "";
const runtimeToken = process.env.ACTIONS_RUNTIME_TOKEN || "";

if (runtimeToken) {
  const escaped = runtimeToken
    .replaceAll("%", "%25")
    .replaceAll("\r", "%0D")
    .replaceAll("\n", "%0A");
  process.stdout.write(`::add-mask::${escaped}\n`);
}

if (!resultsUrl || !runtimeToken) {
  disableRemoteCache("Remote compiler-cache capability unavailable");
} else {
  const sccacheBin = process.env.SCCACHE_BIN || "sccache";
  const daemonEnv = {
    ...process.env,
    ACTIONS_CACHE_SERVICE_V2: "true",
    ACTIONS_RESULTS_URL: resultsUrl,
    ACTIONS_RUNTIME_TOKEN: runtimeToken,
    SCCACHE_IDLE_TIMEOUT: "0",
  };
  // stdio: "ignore" prevents the detached sccache daemon from holding open
  // parent pipes after --start-server exits.
  const started = spawnSync(sccacheBin, ["--start-server"], {
    env: daemonEnv,
    stdio: "ignore",
    timeout: 15000,
  });
  if (started.error || started.status !== 0) {
    disableRemoteCache("Isolated sccache daemon startup unavailable");
  }
}
