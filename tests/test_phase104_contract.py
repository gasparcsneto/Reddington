"""Contract checks: pagination of the HTTP node."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def code(path):
    """The module without its unit tests."""
    text = read(path)
    return text[:text.index("#[cfg(test)]")] if "#[cfg(test)]" in text else text


class Phase104ContractTests(unittest.TestCase):
    def test_the_setting_is_part_of_the_binding_and_checked_with_it(self):
        node = code("src/workflow_http.rs")
        self.assertIn("pub pagination: Option<crate::http_pagination::Pagination>,", node)
        validate = node[node.index("pub fn validate(&self) -> Result<()> {"):node.index("fn reject_header(")]
        self.assertIn("pagination.validate(self.method)?;", validate)
        rule = code("src/http_pagination.rs")
        self.assertIn("#[serde(deny_unknown_fields)]\npub struct Pagination {", rule)
        self.assertIn("pub const MAX_PAGES: u32 = 50;", rule)
        self.assertIn("pub const MAX_INTERVAL_MS: u32 = 5_000;", rule)
        self.assertIn("if !matches!(method, HttpMethod::Get | HttpMethod::Post) {", rule)
        self.assertIn("pub mod http_pagination;", read("src/lib.rs"))

    def test_every_next_page_is_checked_before_it_is_asked_for(self):
        rule = code("src/http_pagination.rs")
        loop = rule[rule.index("pub async fn read_pages<F, Fut>("):rule.index("pub async fn dispatch_paged(")]
        checks = ["if pages >= pagination.max_pages {",
                  "if origin(&next) != home {",
                  "contains_secret_material(&next)",
                  "crate::workflow_http::url_holds_credentials(&next)",
                  "if !asked.insert(next.clone()) {",
                  "request.url = next;"]
        order = [loop.index(mark) for mark in checks]
        self.assertEqual(order, sorted(order))
        # The first address is the measure of "the same host", not the page before.
        self.assertIn("let home = origin(&prepared.url);", loop)
        # Only the address changes from page to page: credential, headers and body are the first request's.
        self.assertEqual(loop.count("request.url = "), 2)
        self.assertNotIn("request.auth_env_var", loop)
        self.assertNotIn("request.credential_auth", loop)
        self.assertNotIn("request.allow_private_hosts", loop)
        # The same items twice in a row, and items past what a step may hand on, end the pages.
        self.assertIn("if previous.as_deref() == Some(encoded.as_str()) {", loop)
        self.assertIn("if used.saturating_add(size) > budget {", loop)
        # Pages are sent as one request is: same helper, same host policy, same redirect rule.
        send = rule[rule.index("pub async fn dispatch_paged("):rule.index("pub fn apply_pages(")]
        self.assertIn("crate::workflow_http::dispatch_explained(&request).await", send)

    def test_the_worker_pages_only_a_node_that_asks_for_it(self):
        main = read("src/main.rs")
        branch = main[main.index("s.prepare_http_for_run(run_id, &node, &input)"):main.index('eprintln!("worker could not settle an HTTP step");')]
        self.assertIn("s.prepare_http_for_run(run_id, &node, &input)?;", branch)
        self.assertIn(".and_then(|http| http.pagination.clone());", branch)
        self.assertIn("(Ok((request, _, scope)), Some(pagination)) => {", branch)
        self.assertIn("reddington::http_pagination::items_budget(&claim.input)", branch)
        self.assertIn("reddington::http_pagination::read_pages(", branch)
        self.assertIn("dispatch_http_page(store_ref, held, &page, workspace, current)", branch)
        self.assertIn("(Ok((request, workspace, scope)), None) => {", branch)
        self.assertIn("dispatch_http_page(&store, &claim, &request, scope.as_deref(), 1)", branch)
        dispatch = main[main.index("async fn dispatch_http_page("):main.index("async fn settle_claim(")]
        self.assertIn("workflow_http::dispatch_explained(request).await", dispatch)
        self.assertIn("workflow_http::dispatch_with_outcome(request).await", dispatch)

    def test_the_helper_hands_on_the_link_header(self):
        helper = read("integrations/http_request.py")
        subset = helper[helper.index("HEADER_SUBSET = {"):helper.index("def emit(")]
        self.assertIn('"link",', subset)
        self.assertIn("def header_map(message):", helper)
        self.assertEqual(helper.count("header_map("), 3)

    def test_the_editor_keeps_and_edits_the_setting(self):
        page = read("web/index.html")
        block = page[page.index('<details id="http-pagination"'):page.index('<pre id="http-node-trace"')]
        for field in ("http-page-mode", "http-page-param", "http-page-start", "http-page-step", "http-page-next",
                      "http-page-items", "http-page-max", "http-page-interval"):
            self.assertIn(f'id="{field}"', block)
        for mode in ("page_number", "offset", "cursor", "next_url", "link_header"):
            self.assertIn(f'<option value="{mode}">', block)
        # In the node's parameters, not in the header.
        self.assertLess(page.index('<section id="http-fields" hidden>'), page.index('<details id="http-pagination"'))
        editor = read("web/editor.js")
        store = editor[editor.index("function storeHttp() {"):editor.index("// List operations arrived with workflow schema 27")]
        # Without this the editor would drop a node's pagination on the next edit.
        self.assertIn("const pagination = readPagination()", store)
        self.assertIn("if (pagination) next.pagination = pagination", store)
        self.assertIn("fillPagination(binding.pagination)", editor)
        module = read("web/http-pagination.js")
        for name in ("export function fillPagination(", "export function readPagination(", "export function describePages("):
            self.assertIn(name, module)
        self.assertIn('include_str!("../web/http-pagination.js"),', read("src/main.rs"))

    def test_ci_docs_and_no_migration(self):
        ci = read(".github/workflows/phase-0.yml")
        self.assertIn("python3 tests/studio_phase104_http_pagination_smoke.py", ci)
        self.assertIn("node --input-type=module --check < web/http-pagination.js", ci)
        self.assertIn("(Phase 104)", read("CHANGELOG.md"))
        self.assertIn("## Phase 104: pagination in the HTTP node", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of pagination in the HTTP node (Phase 104)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("pagination is not converted", read("src/n8n_convert.rs"))
        self.assertIn("== 72", read("tests/studio_phase104_http_pagination_smoke.py"))


if __name__ == "__main__":
    unittest.main()
