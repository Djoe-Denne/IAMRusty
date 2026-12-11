import shutil
import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import Mock

K6 = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(K6 / "ci"))
from browser_recovery import apply_waits_for_epoch_write, epoch_apply_paused


class BrowserRecoveryTests(unittest.TestCase):
    def test_subscriber_lock_without_initialized_projection_is_not_evidence(self):
        sql = Mock(side_effect=["t", "f"])
        self.assertFalse(epoch_apply_paused(sql, "subscriber"))
        self.assertTrue(all(call.args[1] == "subscriber" for call in sql.call_args_list))

    def test_apply_requires_the_actual_subscription_to_wait_on_the_epoch_table(self):
        sql = Mock(return_value="t")
        self.assertTrue(apply_waits_for_epoch_write(sql, "subscriber"))
        query, database = sql.call_args.args
        self.assertEqual(database, "subscriber")
        for expected in ("pg_stat_subscription", "iam_projection", "iam_session_liveness_epochs",
                         "RowExclusiveLock", "NOT l.granted"):
            self.assertIn(expected, query)

    @unittest.skipUnless(shutil.which("node"), "Node is needed for the offline browser protocol probe")
    def test_cutoff_uses_unused_proofs_and_conservative_commit_bounds(self):
        runner = K6 / "tests/browser-recovery-probe.cjs"
        result = subprocess.run(["node", str(runner), str(K6)],
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=15, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
