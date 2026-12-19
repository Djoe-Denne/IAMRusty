"""Real-k6 proof for bounded observations crossing the summary runtime boundary."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parents[1]
K6 = os.environ.get("AIFORALL_K6") or shutil.which("k6")
RUN = "0" * 32
SOURCE = """import {
  observationGauges, observationSummary, recordObservation,
} from __HELPER__;

const gauges = observationGauges('probe_observation', ['attempt', 'status', 'ok', 'count']);
const attempts = { cancel: 1, disabled: 2 };
const names = { 1: 'cancel', 2: 'disabled' };

export default function () {
  recordObservation(gauges,
    { attempt: 'cancel', status: 200, ok: false, count: 1 },
    { attempt: (value) => attempts[value] });
  recordObservation(gauges,
    { attempt: 'disabled', status: 400, ok: __ENV.PROBE_MODE === 'invalid' ? 2 : true, count: 0 },
    { attempt: (value) => attempts[value] });
}

export function handleSummary(data) {
  const observation = observationSummary(data, gauges,
    { attempt: (value) => names[value] }, ['ok']);
  return { [__ENV.K6_SUMMARY_PATH]: JSON.stringify({ observation }) };
}
"""


@unittest.skipUnless(K6 and Path(K6).is_file(), "preinstalled k6 required for observation tests")
class ObservationTests(unittest.TestCase):
    def probe(self, mode):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            helper = json.dumps((HERE / "lib/summary.js").as_uri())
            script = root / "probe.js"
            script.write_text(SOURCE.replace("__HELPER__", helper), encoding="utf-8")
            config = root / "options.json"
            config.write_text("{}", encoding="utf-8")
            summary = root / "summary.json"
            env = {key: value for key, value in os.environ.items()
                   if key.upper() in {"SYSTEMROOT", "WINDIR", "TEMP", "TMP", "HOME", "PATH"}}
            env.update(K6_RUN_ID=RUN, K6_SUMMARY_PATH=str(summary), PROBE_MODE=mode)
            run = subprocess.run(
                [str(K6), "run", "--no-usage-report", "--quiet", "--address", "127.0.0.1:0",
                 "--config", str(config), str(script)],
                env=env, capture_output=True, timeout=15, check=False,
            )
            diagnostic = run.stderr.decode("utf-8", errors="backslashreplace")
            self.assertEqual(run.returncode, 0, diagnostic)
            self.assertTrue(summary.is_file(), diagnostic)
            return json.loads(summary.read_text(encoding="utf-8"))

    def test_latest_gauge_samples_and_boolean_zero_survive_summary_boundary(self):
        self.assertEqual(self.probe("valid"), {"observation": {
            "attempt": "disabled", "status": 400, "ok": True, "count": 0,
        }})

    def test_invalid_boolean_sample_is_not_projected(self):
        self.assertEqual(self.probe("invalid"), {"observation": None})


if __name__ == "__main__":
    unittest.main()
