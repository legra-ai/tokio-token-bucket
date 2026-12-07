"""Check the repository caller of the shared GraphArch Pages workflow."""

from pathlib import Path
import re
import unittest


SHARED_WORKFLOW = "EKGF/grapharch/.github/workflows/publish-repository-pages.yml"
SHARED_REFERENCE = (
    rf"(?m)^    uses: {re.escape(SHARED_WORKFLOW)}@latest"
    r"(?:[ \t]+#[^\n]*)?[ \t]*$"
)


class GraphArchPagesTests(unittest.TestCase):
    def setUp(self):
        root = Path(__file__).resolve().parents[1]
        self.workflow = (root / ".github/workflows/grapharch.yml").read_text()

    def job(self, name):
        match = re.search(
            rf"^  {re.escape(name)}:\n(.*?)(?=^  [\w-]+:\n|\Z)",
            self.workflow, re.MULTILINE | re.DOTALL,
        )
        self.assertIsNotNone(match, f"Missing {name} job")
        return match.group(1)

    def test_calls_the_latest_shared_publisher_with_deployment_enabled(self):
        documentation = self.job("documentation")
        self.assertRegex(documentation, SHARED_REFERENCE)
        self.assertRegex(documentation, r"(?m)^    with:\n      deploy: true$")
        self.assertNotIn("steps:", documentation)

    def test_pinned_publisher_is_rejected(self):
        self.assertNotRegex(
            f"    uses: {SHARED_WORKFLOW}@{'a' * 40} # v999.0.0\n",
            SHARED_REFERENCE,
        )
        for reference in ("main", "v999.0.0", "a" * 41):
            with self.subTest(reference=reference):
                self.assertNotRegex(
                    f"    uses: {SHARED_WORKFLOW}@{reference} # v999.0.0\n",
                    SHARED_REFERENCE,
                )

    def test_regeneration_is_scheduled_and_can_be_triggered_manually(self):
        self.assertIn("  schedule:", self.workflow)
        self.assertIn("  workflow_dispatch:", self.workflow)

    def test_shared_build_waits_for_the_retained_contract_regression(self):
        contract = self.job("publication-contract")
        self.assertIn("python3 scripts/test_grapharch_pages.py", contract)
        self.assertIn("persist-credentials: false", contract)
        self.assertIn("needs: publication-contract", self.job("documentation"))

    def test_write_permissions_are_only_delegated_to_the_shared_workflow(self):
        before_jobs, _ = self.workflow.split("\njobs:\n", 1)
        self.assertIn("permissions:\n  contents: read", before_jobs)
        self.assertNotIn("pages: write", before_jobs)
        self.assertNotIn("id-token: write", before_jobs)
        contract = self.job("publication-contract")
        self.assertNotIn("pages: write", contract)
        self.assertNotIn("id-token: write", contract)
        documentation = self.job("documentation")
        self.assertIn("contents: read", documentation)
        self.assertIn("pages: write", documentation)
        self.assertIn("id-token: write", documentation)
        self.assertNotIn("contents: write", self.workflow)

    def test_deployment_logic_is_not_duplicated_in_the_caller(self):
        for local_publisher in (
            "actions/upload-artifact", "actions/upload-pages-artifact",
            "actions/deploy-pages", "actions/configure-pages",
            "Build the documentation site",
        ):
            self.assertNotIn(local_publisher, self.workflow)


if __name__ == "__main__":
    unittest.main()
