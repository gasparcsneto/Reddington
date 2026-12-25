"""Contract checks for shareable workflow packages."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase42ContractTests(unittest.TestCase):
    def test_packages_are_checked_before_anything_is_read_from_them(self):
        source = (ROOT / "src" / "studio_packages.rs").read_text()
        self.assertIn("SCHEMA_VERSION: i64 = 58", source)
        self.assertIn('FORMAT: &str = "reddington.package"', source)
        validate = source[source.index("pub fn validate"):source.index("fn env_template")]
        self.assertIn("digest(package)", validate)
        self.assertIn("assert_secret_hygiene(package)", validate)
        inspect = source[source.index("pub fn inspect_package"):source.index("pub fn import_package")]
        self.assertLess(inspect.index("validate(package)?"), inspect.index("list_model_providers"))
        # Import goes through inspection, so it never skips the checks.
        imported = source[source.index("pub fn import_package"):source.index("fn read_package")]
        self.assertIn("self.inspect_package(&request.package", imported)
        # Only names of environment variables are recorded, never their values.
        self.assertNotRegex(source, r"env::var\(")
        self.assertIn("std::env::var_os(name).is_some_and", source)

    def test_provider_suggestions_keep_tier_and_location(self):
        source = (ROOT / "src" / "studio_packages.rs").read_text()
        same = source[source.index("let same_class"):source.index("let available", source.index("let same_class"))]
        self.assertIn('need.get("model_tier")', same)
        self.assertIn('need.get("location")', same)
        self.assertRegex(source, r"\.filter\(same_class\)")

    def test_routes_roles_ci_and_studio_wiring(self):
        api = (ROOT / "src" / "studio_packages_api.rs").read_text()
        for route in ("/api/packages", "/api/packages/export", "/api/packages/inspect",
                      "/api/packages/import", "/api/packages/{id}"):
            self.assertIn(f'"{route}"', api)
        self.assertIn("studio_packages_api::routes()", (ROOT / "src" / "main.rs").read_text())
        roles = (ROOT / "src" / "access_roles.rs").read_text()
        self.assertRegex(roles, r'\("/api/packages",\s*Viewer,\s*Editor\)')
        sqlite = (ROOT / "src" / "sqlite.rs").read_text()
        self.assertLess(sqlite.index("access_roles::migrate(&tx)"), sqlite.index("studio_packages::migrate(&tx)"))
        hub = (ROOT / "web" / "integrations-hub.js").read_text()
        for needle in ("packageSection", "/api/packages/inspect", "/api/packages/import", ".reddington.json",
                       "hub-checklist", "flows.picked()"):
            self.assertIn(needle, hub)
        # The header stays as the redesign left it: packages live in Explorer > Integrations.
        page = (ROOT / "web" / "index.html").read_text()
        self.assertNotIn("/api/packages", page)
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase42_packages_smoke.py", workflow)


if __name__ == "__main__":
    unittest.main()
