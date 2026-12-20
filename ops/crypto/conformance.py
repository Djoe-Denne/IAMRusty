"""Shared paths and algorithm names for the isolated conformance checks."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SIGNATURES = ("ML-DSA-87", "SLH-DSA-SHAKE-256s", "SLH-DSA-SHAKE-256f",
              "SLH-DSA-SHA2-256s", "SLH-DSA-SHA2-256f")
