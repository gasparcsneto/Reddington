"""Contract checks: outputs that did not fit."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase73ContractTests(unittest.TestCase):
    def test_fitting_cuts_only_what_is_named_and_says_so(self):
        model = read("src/model.rs")
        fit = model[model.index("pub fn fit_payload("):model.index("pub fn validate_payload(")]
        self.assertIn("if size(payload) <= MAX_PAYLOAD_BYTES {\n        return cut;", fit)
        self.assertIn("while !text.is_char_boundary(keep) {", fit)
        self.assertIn('payload.insert("truncated".into(), Value::Bool(true));', fit)
        self.assertIn('payload.insert("truncated_fields".into(), serde_json::json!(cut));', fit)

    def test_a_page_is_cut_to_fit_and_checked_after(self):
        extract = read("src/workflow_web_extract.rs")
        self.assertIn("const MAX_REPLY_BYTES: usize = 1_048_576;", extract)
        self.assertIn(".take(MAX_REPLY_BYTES as u64 + 1)", extract)
        apply = extract[extract.index("pub fn apply_extract("):extract.index("pub fn planned_web_extract_tx(")]
        self.assertIn('output.insert("links".into(), bounded_links(extracted));', apply)
        self.assertIn('&["markdown", "text", "links", "headings"]', apply)
        self.assertIn('&["text", "markdown", "links", "headings"]', apply)
        self.assertLess(apply.index("crate::model::fit_payload(&mut output, order);"),
                        apply.index("crate::model::validate_payload(&output)?;"))
        # The knowledge base gets the page before it is cut.
        self.assertLess(apply.index("store.ingest_knowledge_document("), apply.index("crate::model::fit_payload("))

    def test_a_response_too_large_is_not_a_passing_fault(self):
        http = read("src/workflow_http.rs")
        oversize = http[http.index("Err(Sent::TooLarge) => ("):http.index("Err(Sent::FileTooLarge) => (")]
        self.assertIn("Err((Failure::InvalidOutput, Some(TOO_LARGE)))", oversize)
        self.assertIn('== Some("HTTP response exceeds the size limit")', http)
        self.assertNotIn("if !status.success() || output.len() > MAX_REPLY_BYTES {\n        return Err(Failure::Transient);", http)
        self.assertIn('crate::model::fit_payload(&mut input, &["body_json_or_text"]);', http)
        main = read("src/main.rs")
        self.assertIn("workflow_http::dispatch_explained(request).await", main)
        self.assertIn("workflow_http::dispatch_with_outcome(request).await", main)
        self.assertIn("s.fail_with_reason(&claim, failure, &reason, now_ms())", main)
        helper = read("integrations/http_request.py")
        self.assertIn('json.dumps(answer, ensure_ascii=False).encode("utf-8", "replace")', helper)
        self.assertIn('if "json" in str(content_type or "").lower() or payload.lstrip()[:1] in (b"{", b"["):', helper)
        self.assertIn('answer["truncated"] = True', helper)
        self.assertNotIn("json.dump(", helper)
        page = read("integrations/web_extract.py")
        self.assertIn('json.dumps(answer, ensure_ascii=False).encode("utf-8", "replace")', page)
        self.assertNotIn("json.dump(", page)

    def test_a_file_is_cut_by_what_its_mode_asks_for(self):
        media = read("src/workflow_media.rs")
        self.assertIn("fit_media(&mut output, binding.mode, own_prompt);", media)
        fit = media[media.index("fn fit_media("):]
        self.assertIn('[prompt, "text", "records"]', fit)
        self.assertIn('["records", prompt, "text"]', fit)
        self.assertIn('let prompt = if own_prompt { "prompt" } else { "" };', fit)

    def test_stored_rows_are_redacted_and_bounded(self):
        files = read("src/workspace_files.rs")
        self.assertIn("serde_json::to_string(&stored_meta(extraction.meta))", files)
        self.assertNotIn("serde_json::to_string(&extraction.meta)", files)
        stored = files[files.index("fn stored_meta("):files.index("#[cfg(test)]")]
        self.assertIn("crate::workflow_resilience::redact_output(meta)", stored)
        self.assertIn('("records", MAX_RECORD_BYTES),', stored)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase73_output_sizes_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 73)", read("CHANGELOG.md"))
        self.assertIn("## Phase 73", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Recorded in Phase 73 and not fixed", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
