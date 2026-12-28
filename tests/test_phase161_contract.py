"""Phase 161: `reddington export`, `import` and `audit`.

The running check is `studio_phase161_cli_export_import_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return "".join(text.split())


class Phase161ContractTests(unittest.TestCase):
    def test_the_commands_reach_the_store_through_its_own_checks(self):
        cli = squash(read("src/admin_cli.rs"))
        # Export is the Studio's export; nothing reads a revision's document around it.
        self.assertIn("store.export_workflow(id,revision)", cli)
        self.assertNotIn("connection", cli)
        self.assertNotIn("rusqlite", cli)
        # Every file is checked before any is written, and the write goes through the library's import.
        check = cli.index("check_import(&workflow).map_err(named)?;")
        write = cli.index(".import_document(workflow,replace,IMPORT_NOTE)")
        self.assertLess(check, write)
        self.assertLess(cli.index("store.require_workspace(id)"), write)

    def test_an_import_checks_the_whole_document_for_secret_material(self):
        resilience = squash(read("src/workflow_resilience.rs"))
        self.assertIn("pubfncheck_import(workflow:&Workflow)->Result<()>{reject_secrets(&serde_json::to_value(workflow)", resilience)
        document = resilience[resilience.index("pubfnimport_document("):resilience.index("pubfninstantiate_template(")]
        self.assertTrue(document.index("check_import(&workflow)?;") < document.index("WorkflowStore::publish("))
        # An unreadable store is an error, not "there is no such workflow".
        self.assertIn("Err(Error::NotFound)=>None,Err(error)=>returnErr(error),", document)

    def test_no_command_takes_a_secret(self):
        cli = read("src/admin_cli.rs")
        usage = cli[cli.index("pub(crate) const USAGE"):cli.index("pub(crate) const EXIT_OK")]
        for word in ("token", "key", "password", "secret"):
            self.assertNotIn(word, usage.lower())

    def test_the_audit_search_is_part_of_the_query(self):
        audit = read("src/studio_audit.rs")
        listing = audit[audit.index("pub fn list_audit_events("):audit.index("#[cfg(test)]")]
        self.assertIn("AND (?6 IS NULL OR instr(lower(", listing)
        self.assertIn("limit as i64,", listing)
        self.assertNotIn("limit * 4", listing)
        self.assertNotIn("haystack", listing)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase161_cli_export_import_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 161)", read("CHANGELOG.md"))
        self.assertIn("## Phase 161: workflows as files and the audit log, from a shell", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the export, import and audit commands (Phase 161)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("reddington import workflows/*.json --replace", read("README.md"))
        main = read("src/main.rs")
        self.assertIn('["export", "import", "audit"].contains(&command.as_str())', main)


if __name__ == "__main__":
    unittest.main()
