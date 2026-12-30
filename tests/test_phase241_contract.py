"""Source contracts for the shared form runner and its admission rules."""
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase241Contract(unittest.TestCase):
    def test_validate_new_forms_at_publication_and_new_admission(self):
        source = read("src/published_apps.rs")
        self.assertIn("crate::published_forms::validate_schema", source)
        self.assertRegex(source, r"Some\(revision\) => Some\(revision\),\s+None => \{\s+crate::published_forms::validate_input")
        forms = read("src/published_forms.rs")
        self.assertIn("reject_secret_value(&Value::Object(input.clone()))", forms)
        self.assertIn("all form fields must be assigned to a page", forms)

    def test_browser_and_compatibility_smokes_remain_in_ci(self):
        ci = read(".github/workflows/phase-0.yml")
        for name in ("phase163_published_idempotency", "phase174_form_fields", "phase241_paged_forms"):
            self.assertIn(f"python3 tests/studio_{name}_smoke.py", ci)
        self.assertIn("python3 tests/studio_phase241_paged_forms_smoke.py --browser", ci)
        row = next(line for line in read("docs/PARITY_MATRIX.md").splitlines() if line.startswith("| Form Trigger and n8n Form"))
        self.assertIn("| Partial |", row)
        self.assertIn("no file or password field", row)
        self.assertIn("Phase 241", row)


if __name__ == "__main__":
    unittest.main()
