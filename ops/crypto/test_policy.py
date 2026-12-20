"""Closed positive and mutation controls for the required CI policy."""
from pathlib import Path
import unittest

import policy


class PolicyTests(unittest.TestCase):
    def mutate(self, path, before, after):
        text = (policy.ROOT / path).read_text(encoding="utf-8-sig")
        self.assertIn(before, text)
        policy.check(path, text)
        with self.assertRaises(policy.Rejected):
            policy.check(path, text.replace(before, after, 1))

    def test_password_work_parameters_and_wire_name(self):
        for old, new in (("524_288", "262_144"), ("PASSES: u32 = 3", "PASSES: u32 = 1"),
                         ("LANES: u32 = 4", "LANES: u32 = 1"), ("SALT_BYTES: usize = 16", "SALT_BYTES: usize = 8"),
                         ("OUTPUT_BYTES: usize = 32", "OUTPUT_BYTES: usize = 16"),
                         ("Algorithm::Argon2id", "Algorithm::Argon2i"), ("V0x13", "V0x10"),
                         ("m524288", "m65536"), ("Params::new(MEMORY_KIB", "Params::new(65536")):
            with self.subTest(field=old):
                self.mutate(policy.KDF, old, new)

    def test_wrong_purpose_and_transport(self):
        for old, new in (("sha2-512", "sha2-256"), ("hmac/iam-password", "hmac/data"),
                         ("verify/iam-password", "verify/other")):
            with self.subTest(field=old):
                self.mutate(policy.PROTECT, old, new)
        self.mutate(policy.RECORD, "user.as_bytes()", "&[0; 16]")
        for field in (policy.PROTECT, policy.HIVE_TRANSIT):
            self.mutate(field, "transit_transport::client(", "Client::new(")
        for old, new in (("&[&TLS13]", "&[&TLS12]"), ("kx_group::X25519MLKEM768", "kx_group::X25519"),
                         ("TLS13_AES_256_GCM_SHA384", "TLS13_AES_128_GCM_SHA256"),
                         ("https_only(true)", "https_only(false)"), ("no_proxy()", "danger_accept_invalid_certs(true)")):
            with self.subTest(field=old):
                self.mutate(policy.TRANSPORT, old, new)

    def test_config_cannot_select_an_unqualified_mode_or_inline_credential(self):
        example = policy.IAM + "config/example.toml"
        for old, new in (('"standard"', '"isolated_fixture"'), ('"standard"', '"max"'),
                         ("workers = 2", "workers = 0"), ("workers = 2", "workers = 2\nmemory_kib = 65536"),
                         ("token_file =", "token ="), ("https://verifier.", "http://verifier."),
                         ("X25519MLKEM768", "X25519"),
                         ('["RS256"]', '["HS256"]')):
            with self.subTest(field=old):
                self.mutate(example, old, new)

    def test_new_boundary_requires_review_even_for_an_existing_algorithm(self):
        path = "services/New/infra/src/issuer.rs"
        policy.check(path, "fn ordinary_change() {} // Recherche des groupes")
        for body in ("Algorithm::HS256", "Algorithm :: RS256", "HMAC_SHA1_FOR_LEGACY_USE_ONLY",
                     "argon2::Argon2::default()", "ml_dsa::SigningKey", "AES_128_GCM", "des::Des"):
            with self.subTest(body=body), self.assertRaises(policy.Rejected):
                policy.check(path, body)
        for name in ("bcrypt", "ml-dsa", "argon2", "des"):
            with self.subTest(dependency=name), self.assertRaises(policy.Rejected):
                policy.check(str(Path(path).with_name("Cargo.toml")),
                             f"[target.'cfg(windows)'.dependencies]\nalias = {{package='{name}',version='1'}}")


if __name__ == "__main__":
    unittest.main()
