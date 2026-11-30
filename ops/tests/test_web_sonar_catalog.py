import contextlib
from io import BytesIO, StringIO
import json
import sys
import unittest
from unittest.mock import patch

import web_sonar_catalog as sonar


RULE = {
    "key": "typescript:S1", "name": "Example rule", "scope": "MAIN",
    "type": "BUG", "status": "READY", "params": [{"key": "threshold", "defaultValue": "10"}],
}
SECOND_RULE = {**RULE, "key": "typescript:S2"}


def page(total, *rules):
    return BytesIO(json.dumps({"total": total, "rules": rules}).encode())


class SonarCatalogTests(unittest.TestCase):
    def test_pagination_refuses_drift_and_duplicate_keys(self):
        for second_page, reason in (
            (page(3, SECOND_RULE), "changed"),
            (page(2, RULE), "Duplicate rule"),
            (page(2), "Incomplete"),
        ):
            with self.subTest(reason=reason), \
                 patch.object(sonar, "urlopen", side_effect=[page(2, RULE), second_page]), \
                 self.assertRaisesRegex(ValueError, reason):
                sonar.catalog("test-org", "test-profile")

    def test_profile_export_keeps_default_and_effective_parameters_distinct(self):
        settings = {RULE["key"]: [{
            "qProfile": "test-profile", "params": [{"key": "threshold", "value": "15"}],
        }]}
        pages = [({RULE["key"]: RULE, SECOND_RULE["key"]: SECOND_RULE}, {}),
                 ({RULE["key"]: RULE}, settings), ({SECOND_RULE["key"]: SECOND_RULE}, {})]
        cli = ["catalog", "--organization", "test-org", "--profile", "test-profile"]
        with patch.object(sys, "argv", cli):
            output = StringIO()
            with patch.object(sonar, "catalog", side_effect=pages), contextlib.redirect_stdout(output):
                sonar.main()
            self.assertIn('typescript:S1\tExample rule\tREADY\tBUG\tMAIN\t\tTrue', output.getvalue())
            self.assertIn('""threshold"": ""10""', output.getvalue())
            self.assertIn('""threshold"": ""15""', output.getvalue())
            for inputs, reason in (
                ([*pages[:2], ({RULE["key"]: RULE}, {})], "not partition"),
                ([pages[0], ({RULE["key"]: RULE}, {}), pages[2]], "Ambiguous profile activation"),
            ):
                with self.subTest(reason=reason), \
                     patch.object(sonar, "catalog", side_effect=inputs), \
                     contextlib.redirect_stdout(StringIO()), self.assertRaisesRegex(ValueError, reason):
                    sonar.main()
