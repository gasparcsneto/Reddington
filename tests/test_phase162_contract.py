"""Phase 162: a workspace's monthly limit that stops model calls.

The running check is `studio_phase162_month_budget_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return "".join(text.split())


class Phase162ContractTests(unittest.TestCase):
    def test_the_switch_is_off_unless_asked_for(self):
        budget = squash(read("src/studio_budget.rs"))
        # Left out of a save, the switch is "not said", and what is stored is kept.
        self.assertIn('#[serde(default,skip_serializing_if="Option::is_none")]pubenforce:Option<bool>,', budget)
        self.assertIn("VALUES(?1,?2,?3,?4,COALESCE(?5,0),COALESCE(?6,0))", budget)
        self.assertIn("enforce=COALESCE(?5,workspace_budgets.enforce)", budget)
        self.assertIn('"workspace_budgets","enforce","INTEGERNOTNULLDEFAULT0",', budget)
        # Only a budget that is enforced and above zero holds anything.
        self.assertIn("WHEREw.id=?1ANDb.enforce=1ANDb.monthly_limit_usd>0", budget)
        # No version line is moved for it.
        self.assertEqual(read("src/studio_budget.rs").count("PRAGMA user_version"), 1)

    def test_the_limit_is_looked_at_where_a_step_is_handed_out(self):
        store = squash(read("src/sqlite.rs"))
        claim = store[store.index("letcalls_models=crate::run_token_relay::streams(node.kind);"):]
        claim = claim[:claim.index("letinput:String=")]
        # Only for steps that call models, inside the claim's own transaction, before the step is leased.
        self.assertIn("letmonth_left=ifcalls_models{crate::studio_budget::month_left(&tx,&workflow_id,now)?}else{None};", claim)
        self.assertIn(".filter(|left|*left<=0.0).map(|_|crate::run_limits::LimitKind::MonthBudget)", claim)
        self.assertIn("stop_at_limit(&tx,run_id,&node_id,kind,now)?;", claim)
        self.assertIn("month_left_usd:month_left,", claim)
        # A failure to read the budget fails the claim; it is not read as "no limit".
        self.assertNotIn("month_left(&tx,&workflow_id,now).unwrap_or", claim)
        self.assertNotIn("month_left(&tx,&workflow_id,now).ok()", claim)

    def test_a_step_is_held_to_what_the_month_had_left(self):
        limits = squash(read("src/run_limits.rs"))
        self.assertIn(".month_left_usd.is_some_and(|left|self.own_cost_usd()>=left)", limits)
        self.assertIn('Self::MonthBudget=>"run_limit_month_budget",', limits)

    def test_a_spend_is_counted_in_the_workspace_written_with_it(self):
        limits = squash(read("src/run_limits.rs"))
        write = limits[limits.index("pub(crate)fnrecord(tx:&Transaction<'_>,spend:&StepSpend,now:i64)->Result<()>{"):]
        write = write[:write.index("///Arun'sceilingsandspend,fortheStudio.")]
        self.assertIn("(SELECTCOALESCE(w.workspace_id,'default')FROMrunsrJOINworkflowswONw.id=r.workflow_idWHEREr.id=?1))", write)
        # Written once: a later write of the same step's spend does not move it.
        self.assertIn("workspace_id=COALESCE(run_model_spend.workspace_id,excluded.workspace_id)", write)
        budget = squash(read("src/studio_budget.rs"))
        # The month's sum is of what was written in that month for that workspace, and asks nothing of when a run began.
        self.assertIn('"SELECTCOALESCE(SUM(cost_usd),0.0)FROMworkspace_month_spendWHEREworkspace_id=?1ANDmonth_start_ms=?2"', budget)
        month = budget[budget.index("pub(crate)fnmonth_metered_cost("):budget.index("pub(crate)fnmonth_left(")]
        self.assertNotIn("created_ms", month)
        # A write charges the month what it added, to the workspace kept with the spend.
        self.assertIn("letadded=spend.cost_usd-before;ifadded>0.0{", write)
        self.assertIn('add_to_month(tx,workspace.as_deref().unwrap_or("default"),now,added)?;', write)
        # Rows from before the column are placed when the store is opened, not left to follow their workflow.
        self.assertIn("UPDATErun_model_spendSETworkspace_id=(SELECTCOALESCE(w.workspace_id,'default')FROMrunsrJOINworkflowswONw.id=r.workflow_idWHEREr.id=run_model_spend.run_id)WHEREworkspace_idISNULL", limits)

    def test_the_studio_has_the_switch_and_names_the_stop(self):
        page = read("web/index.html")
        self.assertIn('<input id="analytics-budget-enforce" type="checkbox"> Stop model calls at the limit', page)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("analytics-budget-enforce", header)
        analytics = read("web/studio-analytics.js")
        self.assertIn("enforce: document.getElementById('analytics-budget-enforce')?.checked === true,", analytics)
        self.assertIn("enforce.checked = costs.budget?.enforce === true", analytics)
        self.assertIn("run_limit_month_budget: 'workspace monthly budget',", read("web/run-limits.js"))

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase162_month_budget_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A monthly limit that stops model calls (Phase 162)", read("CHANGELOG.md"))
        self.assertIn("## Phase 162: a monthly limit that stops model calls", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the monthly limit that stops model calls (Phase 162)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
