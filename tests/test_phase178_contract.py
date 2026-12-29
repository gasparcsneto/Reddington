"""Phase 178: `reddington doctor`, as the source says it.

The running check is `studio_phase178_doctor_smoke.py`; this one needs no server.
"""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    """Without spaces and line breaks, so a reformatting does not change what is compared."""
    return re.sub(r"\s+", "", text)


def body_of(source, start):
    rest = source[source.index(start):]
    return rest[:rest.index("\n}\n") + 3]


class Phase178ContractTests(unittest.TestCase):
    def test_the_command_runs_before_anything_that_can_stop_a_start(self):
        main = read("src/main.rs")
        self.assertIn("mod doctor_cli;", main)
        self.assertIn('[command, rest @ ..] if command == "doctor" => {', main)
        run = "if let Some(json) = doctor {\n        std::process::exit(doctor_cli::run(&path, json));\n    }"
        self.assertIn(run, main)
        start = main[main.index("async fn main()"):]
        # Before the address is parsed, the sandbox and harness files are read, and the database is opened.
        for later in ('let address: SocketAddr = std::env::var("REDDINGTON_ADDR")', "reddington::sandbox::configure()?;",
                      "reddington::harness::configure()?;", "let mut database = SqliteStore::open(path)?;"):
            self.assertLess(start.index(run), start.index(later), later)
        self.assertIn("doctor [--json]", main[main.index('_ => return Err("usage: reddington'):][:200])

    def test_exit_codes_and_the_one_flag(self):
        cli = read("src/doctor_cli.rs")
        parse = squash(body_of(cli, "pub(crate) fn parse("))
        self.assertIn('[]=>Ok(false),[flag]ifflag=="--json"=>Ok(true),_=>Err(USAGE.into()),', parse)
        self.assertIn("std::process::exit(64);", body_of(cli, "pub(crate) fn abort("))
        run = squash(body_of(cli, "pub(crate) fn run("))
        self.assertTrue(run.endswith("ifreport.ok{0}else{1}}"), run[-60:])
        # The settings are read before the database is opened, as the server does.
        self.assertLess(run.index("studio_doctor::settings()"), run.index("studio_doctor::database(path)"))
        # Nothing shaped like a secret is printed.
        self.assertLess(run.index("if!studio_doctor::shows_no_secret(&report)"), run.index("println!"))
        self.assertLess(run.index("if!studio_doctor::shows_no_secret(&report)"), run.index("print!(\"{}\",studio_doctor::lines(&report));"))

    def test_only_a_failure_fails(self):
        system = read("src/studio_system.rs")
        self.assertIn("ok: level != Level::Failed,", body_of(system, "impl SelfCheckItem {"))
        doctor = squash(body_of(read("src/studio_doctor.rs"), "pub fn report("))
        self.assertIn("letfailed=of(Level::Failed);Report{ok:failed==0,", doctor)
        # A check that ends in a warning carries its fix; one that fails carries the fix of its name.
        judged = squash(body_of(system, "fn judged("))
        self.assertIn("Ok(Seen{detail,fix:None})=>SelfCheckItem::new(name,Level::Ok,detail,None),", judged)
        self.assertIn("Ok(Seen{detail,fix})=>SelfCheckItem::new(name,Level::Warning,detail,fix),", judged)
        self.assertIn("Err(error)=>SelfCheckItem::new(name,Level::Failed,error.to_string(),fix_for(name)),", judged)

    def test_the_self_check_has_the_four_new_checks_and_keeps_the_five(self):
        check = squash(body_of(read("src/studio_system.rs"), "pub fn self_check("))
        order = ['timed("database_read"', 'timed("database_write"', 'timed("database_integrity"', 'timed("starter_templates"',
                 'timed("node_registry"', 'timed("helper_scripts"']
        for name in order:
            self.assertIn(name, check)
        listed = check[check.index("letchecks=vec!["):]
        self.assertIn("database_read_check,database_write_check,integrity_check,database_capacity(store),"
                      "templates_check,registry_check,helpers_check,"
                      'judged("model_providers",||model_providers(store)),judged("credential_profiles",||credential_profiles(store)),'
                      'judged("dead_letters",||dead_letters(store)),];', listed)
        system = read("src/studio_system.rs")
        self.assertIn('query_row("PRAGMA quick_check(1)", [], |row| row.get(0))', system)
        self.assertIn("SELECT COUNT(*) FROM dlq_entries WHERE status='open'", system)
        # A variable that is set but empty is not set.
        self.assertIn("std::env::var_os(name).is_none_or(|value| value.is_empty())", system)
        # What a variable holds is never read into a finding: only whether it is there.
        for function in ("fn model_providers(", "fn credential_profiles("):
            self.assertNotIn("env::var(", body_of(system, function))

    def test_the_write_check_is_one_transaction_and_touches_nothing_of_that_name(self):
        system = (ROOT / "src/studio_system.rs").read_text()
        body = system[system.index("fn write_round_trip("):system.index("fn validate_templates(")]
        # One write transaction, committed; no step outside it.
        self.assertIn("let tx = store.write()?;", body)
        self.assertIn("tx.commit()?;", body)
        self.assertNotIn("store.connection", body)
        # What already bears the name is looked for first, in any letter case, and stops the check.
        taken = body.index("FROM main.sqlite_master WHERE name=?1 COLLATE NOCASE")
        made = body.index("CREATE TABLE main.reddington_self_check")
        self.assertLess(taken, body.index("if taken != 0 {"))
        self.assertLess(body.index("if taken != 0 {"), made)
        self.assertLess(made, body.index("DROP TABLE main.reddington_self_check;"))
        for gone in ("IF NOT EXISTS", "IF EXISTS", "DELETE FROM"):
            self.assertNotIn(gone, body)
        self.assertIn("it was left as it is and no write was tried", body)
        for name in ("the_write_check_is_committed_to_the_file_and_leaves_nothing",
                     "the_write_check_leaves_what_already_bears_its_name_as_it_is",
                     "a_write_check_that_fails_half_way_leaves_nothing",
                     "two_write_checks_at_once_do_not_meet_each_other_s_table"):
            self.assertIn(f"fn {name}()", system)
        smoke = (ROOT / "tests/studio_phase178_doctor_smoke.py").read_text()
        self.assertIn("the_write_check_beside_another(binary, tmp)", smoke)
        limits = (ROOT / "docs/RELEASE_READINESS.md").read_text()
        self.assertIn("**The doctor is not read-only on a database of this layout.**", limits)
        self.assertIn("is left as it is: the check", limits)

    def test_an_older_database_is_not_opened(self):
        database = body_of(read("src/studio_doctor.rs"), "pub fn database(")
        self.assertIn("Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)", database)
        opened = "SqliteStore::open(path)"
        self.assertEqual(database.count(opened), 1)
        for before in ("if !path.exists() {", "if layout > current {", "if layout < current {"):
            self.assertLess(database.index(before), database.index(opened), before)
        # Each of those ends the look there.
        self.assertEqual(database.count("return vec!["), 4)
        self.assertNotIn("create_dir", read("src/studio_doctor.rs") .split("#[cfg(test)]")[0])
        self.assertNotIn("create_dir", read("src/doctor_cli.rs"))

    def test_the_settings_are_read_as_the_server_reads_them(self):
        doctor = read("src/studio_doctor.rs")
        settings = body_of(doctor, "pub fn settings(")
        for read_as in ("crate::queue_workers::parse_worker_count(", "crate::sandbox::configure()", "crate::harness::configure()",
                        "crate::ops_guard::configure()"):
            self.assertIn(read_as, settings)
        self.assertLess(settings.index("crate::sandbox::configure()"), settings.index("crate::harness::configure()"))
        self.assertIn("if both {\n        checks.push(isolation());", settings)
        cli = read("src/doctor_cli.rs")
        self.assertIn("identity::Identity::load()", cli)
        self.assertIn("if !address.ip().is_loopback() && !in_container {", cli)
        self.assertIn("reddington::ops_guard::open_without_sign_in(address, false)", cli)
        self.assertIn('raw.unwrap_or_else(|| "127.0.0.1:3217".into())', cli)

    def test_the_studio_draws_a_warning_and_its_fix(self):
        page = read("web/system-health.js")
        self.assertIn("warning: 'WARN'", page)
        self.assertIn("failed: 'FAIL'", page)
        self.assertIn("item.dataset.level = check.level", page)
        self.assertIn("fix.textContent = `Fix: ${check.fix}`", page)
        self.assertIn("Self-check passed with ${warnings} warning", page)
        self.assertIn('.system-health-check[data-level="warning"]', read("web/style.css"))
        # Nothing new in the page itself: the list and its button were there.
        self.assertNotIn("doctor", read("web/index.html").lower())

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase178_doctor_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### `reddington doctor` says whether an installation is in order (Phase 178)", read("CHANGELOG.md"))
        self.assertIn("### Limits of the doctor command (Phase 178)", read("docs/RELEASE_READINESS.md"))
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        self.assertLess(guide.index("## Phase 178: `reddington doctor` says whether an installation is in order"),
                        guide.index("## Phase 177: a schedule that fires once, a length of time after it is set"))
        self.assertIn("reddington doctor --json", read("README.md"))
        matrix = read("docs/PARITY_MATRIX.md").splitlines()
        for title, still in (("| Failure handling |", "no automatic re-run and no reminders"),
                             ("| Configuration, setup wizard, doctor |", "no setup wizard")):
            row = next(line for line in matrix if line.startswith(title))
            self.assertIn("| Partial |", row)
            self.assertIn("Phase 178", row)
            self.assertIn(still, row)


if __name__ == "__main__":
    unittest.main()
