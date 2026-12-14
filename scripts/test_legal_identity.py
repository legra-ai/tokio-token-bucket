"""Regression checks for the legal copyright holder."""
from pathlib import Path
import unittest


class LegalIdentityTests(unittest.TestCase):
    def test_license_names_legal_owner(self):
        root = Path(__file__).resolve().parents[1]
        self.assertIn("Copyright (c) 2026 DataRoad Inc, Delaware, USA, trading as Legra",
                      (root / "LICENSE-MIT").read_text())


if __name__ == "__main__":
    unittest.main()
