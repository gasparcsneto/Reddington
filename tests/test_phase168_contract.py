"""Phase 168: one time zone for a whole workflow.

The running check is `studio_phase168_workflow_time_zone_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return "".join(text.split())


class Phase168ContractTests(unittest.TestCase):
    def test_the_setting_is_part_of_the_workflow_and_checked_when_it_is_saved(self):
        model = squash(read("src/model.rs"))
        self.assertIn('#[serde(default,skip_serializing_if="Option::is_none")]pubtime_zone:Option<String>,', model)
        self.assertIn("ifletSome(zone)=&self.time_zone{crate::workflow_zone::validate(zone)?;}", model)
        zone = squash(read("src/workflow_zone.rs"))
        self.assertIn('pubconstVARS_KEY:&str="$time_zone";', zone)
        self.assertIn("crate::schedule_zone::zone(name)", zone)
        self.assertIn("ifname.is_empty()||name.len()>MAX_NAME||name.trim()!=name{", zone)

    def test_the_zone_travels_with_the_variables_and_is_not_one(self):
        zone = squash(read("src/workflow_zone.rs"))
        # Put in only after it was read on this host.
        self.assertIn("ifletSome(zone)=zone{validate(&zone)?;vars.insert(VARS_KEY.into(),zone);}", zone)
        variables = squash(read("src/workspace_vars.rs"))
        self.assertIn("crate::workflow_zone::carry(&mutvars,zone)?;", variables)
        # A token reaches a variable only through a variable's key.
        self.assertIn("vars.get(key).filter(|_|valid_variable_key(key))", variables)
        self.assertNotIn('strip_prefix("vars."){returnvars.get(key)', variables)
        self.assertNotIn('strip_prefix("vars."){returnvars.contains_key(key)', variables)

    def test_a_run_reads_the_zone_of_the_revision_it_was_started_with(self):
        zone = squash(read("src/workflow_zone.rs"))
        of_run = zone[zone.index("pubfnof_run("):zone.index("pubfnnewest(")]
        # The revision is the run's own, not the newest one.
        self.assertIn("FROMrunsrJOINrevisionsvONv.workflow_id=r.workflow_idANDv.revision=r.revisionWHEREr.id=?1", of_run)
        self.assertNotIn("MAX(revision)", of_run)
        variables = read("src/workspace_vars.rs")
        in_tx = squash(variables[variables.index("pub fn vars_for_run_tx("):variables.index("#[cfg(test)]")])
        self.assertIn("crate::workflow_zone::of_run(tx,run)?", in_tx)
        self.assertNotIn("newest", in_tx)
        by_run = squash(variables[variables.index("pub fn vars_for_run("):variables.index("pub fn interpolate_workflow_text(")])
        self.assertIn("crate::workflow_zone::of_run(&self.connection,run_id)?.ok_or(Error::NotFound)?", by_run)
        self.assertNotIn("newest", by_run)
        # By workflow id: the step in progress decides, and only for its own workflow.
        by_id = squash(variables[variables.index("pub fn vars_for_workflow("):variables.index("pub fn vars_for_run(")])
        self.assertIn("Some(spend)=>crate::workflow_zone::of_run(&self.connection,spend.run_id)?,", by_id)
        self.assertIn("Some((owner,zone))ifowner==workflow_id=>zone,", by_id)
        self.assertIn("_=>crate::workflow_zone::newest(&self.connection,workflow_id)?,", by_id)
        # A step that holds its claim asks by run.
        for path in ("src/workflow_code.rs", "src/workflow_knowledge.rs", "src/workflow_loop.rs",
                     "src/workflow_notify.rs", "src/workflow_transform.rs", "src/sqlite.rs"):
            self.assertIn("vars_for_run(claim.run_id)?", read(path), path)
        self.assertIn("s.vars_for_run(run_id)?", read("src/main.rs"))
        # The newest revision is read in two places only: with no step in hand, and in the preview.
        users = [path.name for path in sorted((ROOT / "src").glob("*.rs"))
                 if "workflow_zone::newest(" in path.read_text()]
        self.assertEqual(users, ["studio_expressions.rs", "workspace_vars.rs"])
        self.assertEqual(variables.count("workflow_zone::newest("), 1)
        smoke = read("tests/studio_phase168_workflow_time_zone_smoke.py")
        self.assertIn("def pinned(base, echo, apart):", smoke)
        self.assertIn('worker_mode="external"', smoke)
        # A script is handed variables only, and a preview does not bring its own clock.
        self.assertIn(".filter(|(key,_)|crate::workspace_vars::valid_variable_key(key))", squash(read("src/workflow_code.rs")))
        preview = squash(read("src/studio_expressions.rs"))
        self.assertIn("vars.remove(crate::workflow_zone::VARS_KEY);crate::workflow_zone::carry(&mutvars,zone)?;", preview)
        self.assertLess(preview.index("merge_context(&mutvars,&mutinput,&request.context);"),
                        preview.index("vars.remove(crate::workflow_zone::VARS_KEY);"))

    def test_the_clock_a_token_reads_is_the_workflows(self):
        variables = squash(read("src/workspace_vars.rs"))
        self.assertIn("fnclock(raw:&str,vars:&BTreeMap<String,String>)->Option<String>{", variables)
        self.assertIn("Some(zone)=>datetime::now().in_zone(&zone),", variables)
        self.assertEqual(variables.count("clock(raw,vars)") + variables.count("clock(head,vars)"), 3)

    def test_a_schedule_and_a_date_step_take_the_zone_only_where_they_name_none(self):
        triggers = squash(read("src/studio_triggers.rs"))
        self.assertIn("letexpr=crate::workflow_zone::scheduled(expr,workflow.time_zone.as_deref());parse_trigger_schedule(&expr)?;", triggers)
        patch = triggers[triggers.index("pubfnpatch_trigger("):triggers.index("pubfndelete_trigger(")]
        zone_read = "letzone=crate::workflow_zone::named(&Self::read_stored_workflow_json(&tx,id)?);"
        self.assertIn(zone_read, patch)
        self.assertLess(patch.index("lettx=self.write()?;"), patch.index(zone_read))
        zone = squash(read("src/workflow_zone.rs"))
        self.assertIn('letfollows_no_clock=line.starts_with("@every")||line.starts_with("interval:")||line.starts_with("in:");', zone)
        self.assertIn('letown_zone=line.starts_with("TZ=")||line.starts_with("CRON_TZ=")||line.strip_prefix("at:")', zone)
        transform = squash(read("src/workflow_transform.rs"))
        self.assertIn("Some(zone)ifbinding.utc_offset.is_none()&&reads_a_clock(binding.operation)=>{", transform)
        for operation in ("DateNow", "DateFormat", "DateAdd", "DateDiff", "DateExtract", "DateRound"):
            self.assertIn(f"TransformOp::{operation}", transform[transform.index("fnreads_a_clock("):transform.index("fnzone_of(")])

    def test_the_converter_keeps_the_zone_or_says_why_not(self):
        convert = squash(read("src/n8n_convert.rs"))
        self.assertIn('Some(zone)ifcrate::workflow_zone::validate(zone).is_ok()=>{workflow["time_zone"]=json!(zone);}', convert)
        self.assertIn('Some("DEFAULT")=>pending.push(', convert)

    def test_the_studio_has_the_zone_among_the_workflows_settings(self):
        page = read("web/index.html")
        self.assertIn('<input id="workflow-time-zone" maxlength="64" spellcheck="false" autocomplete="off" placeholder="UTC" list="workflow-time-zones">', page)
        # In the overflow menu, beside the other settings of the workflow: nothing new on the bar itself.
        self.assertLess(page.index('id="header-overflow-menu"'), page.index('id="workflow-time-zone"'))
        self.assertLess(page.index('id="run-keep-failure"'), page.index('id="workflow-time-zone"'))
        self.assertLess(page.index('id="workflow-time-zone"'), page.index('id="version-note"'))
        limits = read("web/run-limits.js")
        self.assertIn("const ZONE_ID = 'workflow-time-zone'", limits)
        self.assertIn("    if (zone) workflow.time_zone = zone\n    else delete workflow.time_zone", limits)
        # Every input is read before any is stored.
        store = limits[limits.index("  function store() {"):]
        self.assertLess(store.index("readZone()"), store.index("storeKeep(workflow, keep)"))
        self.assertLess(store.index("const keep = readKeep()"), store.index("storeZone(workflow, readZone())"))

    def test_test_databases_have_names_of_their_own(self):
        scaffold = squash(read("tests/durable.rs"))
        self.assertIn("letmade=MADE.fetch_add(1,std::sync::atomic::Ordering::Relaxed);", scaffold)
        self.assertIn('"reddington-{}-{nonce}-{made}"', scaffold)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase168_workflow_time_zone_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### One time zone for a whole workflow (Phase 168)", read("CHANGELOG.md"))
        self.assertIn("## Phase 168: one time zone for a whole workflow", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of one time zone for a whole workflow (Phase 168)", read("docs/RELEASE_READINESS.md"))
        matrix = read("docs/PARITY_MATRIX.md")
        self.assertIn("| Workflow settings (error workflow, timezone, save options, timeout, order) | Partial |", matrix)
        self.assertIn("Phase 168: one `time_zone` per workflow", matrix)


if __name__ == "__main__":
    unittest.main()
