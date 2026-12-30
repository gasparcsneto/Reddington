"""Phase 174: the three typed form fields and the converted n8n form pages, as the source says them."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return re.sub(r"\s+", "", text)


class Phase174Contract(unittest.TestCase):
    def test_the_three_types_are_types_of_the_form_and_no_password_is(self):
        form = read("src/workflow_human_input.rs")
        kinds = form[form.index("pub enum FieldType {"):form.index("impl FieldType {")]
        self.assertEqual(re.findall(r"^    (\w+),$", kinds, re.M), ["Text", "Textarea", "Select", "Boolean", "Number", "Date", "Email", "Time"])
        for name in ("number", "date", "email", "time"):
            self.assertIn(f'=> "{name}",', form)
        self.assertNotIn("Password", kinds)
        self.assertNotIn("File", kinds)

    def test_every_answer_of_a_typed_field_goes_through_one_check(self):
        form = read("src/workflow_human_input.rs")
        coerce = form[form.index("fn coerce_value("):form.index("fn parse_decision(")]
        self.assertIn("FieldType::Number | FieldType::Date | FieldType::Email | FieldType::Time => {", coerce)
        self.assertIn("matchtyped_value(field,&value)?{", squash(coerce))
        self.assertIn("None if field.required => Err(Error::Invalid(format!(", coerce)
        typed = form[form.index("fn typed_value("):form.index("#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]\n#[serde(rename_all = \"snake_case\")]\npub enum OnReject")]
        self.assertIn("crate::notify_email::valid_address(text.trim())", typed)
        self.assertIn("is_calendar_day(text.trim())", typed)
        self.assertIn("number_of(value)", typed)
        self.assertIn("valid_time_of_day", typed)
        # A value given beforehand is checked the same way when the workflow is saved.
        validate = form[form.index("impl HumanInputField {"):form.index("fn default_title()")]
        self.assertIn("typed_value(self, default)", validate)
        # A number is finite, and a day is one of the calendar.
        self.assertIn(".filter(|number|number.is_finite())", squash(form))
        self.assertIn("crate::datetime::days_in_month(i64::from(year), month)", form)

    def test_the_pages_offer_and_draw_the_types(self):
        studio = read("web/human-input-studio.js")
        self.assertIn("for (const value of ['text', 'textarea', 'select', 'boolean', 'number', 'date', 'email', 'time']) {", studio)
        self.assertIn("if (['number', 'date', 'email', 'time'].includes(field.field_type)) control.type = field.field_type", studio)
        runner = read("web/app-runner.js")
        self.assertIn("new Map([['boolean', 'checkbox'], ['number', 'number'], ['integer', 'number'], ['date', 'date'], ['email', 'email'], ['time', 'time']])", runner)
        self.assertIn("const choices = field.type === 'select' && Array.isArray(field.options) ? field.options : null", runner)
        # A number left empty is not sent as zero.
        self.assertIn("(input.value === '' ? null : Number(input.value))", runner)
        self.assertNotIn("? Number(input.value) : input.value", runner)
        self.assertIn("...(needed ? { required: needed.includes(name) } : {}),", runner)

    def test_the_converter_reads_one_list_of_fields_for_pages_and_trigger(self):
        convert = read("src/n8n_convert.rs")
        fields = convert[convert.index("fn form_fields("):convert.index("const FIELDS_LEFT_OUT")]
        for n8n, here in (("text", "text"), ("textarea", "textarea"), ("number", "number"), ("date", "date"), ("email", "email")):
            self.assertIn(f'"{n8n}" => "{here}",', fields)
        self.assertIn('"dropdown" | "radio" => "select",', fields)
        # Nothing else is carried: a password or a file is counted as left out.
        self.assertNotIn("password", fields)
        self.assertIn("fields.left_out += 1;", fields)
        # Each field is one the form node itself accepts.
        self.assertIn(".is_ok_and(|field| field.validate().is_ok());", fields)
        self.assertEqual(convert.count("form_fields(parameters)"), 2)
        self.assertIn('"form" if text(parameters, "operation").unwrap_or("page") == "page" => {', convert)
        self.assertIn('"formTrigger" => {\n            form_trigger(parameters, &mut notes);', convert)
        wait = convert[convert.index("fn wait(id: &str"):convert.index("/// \"At least 5\"")]
        self.assertIn('"form" => {\n            if let Some(page) = form_page(id, parameters, notes) {\n                return page;', wait)

    def test_the_smoke_is_in_ci_and_the_documents_say_what_is_not_done(self):
        self.assertIn("python3 tests/studio_phase174_form_fields_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 174)", read("CHANGELOG.md"))
        self.assertIn("## Phase 174:", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        limits = read("docs/RELEASE_READINESS.md")
        section = limits[limits.index("(Phase 174)"):limits.index("(Phase 173)")]
        for said in ("There is no\n  password field, on purpose", "No n8n was run", "not on a public page", "checked by the browser only"):
            self.assertIn(said, section)
        matrix = read("docs/PARITY_MATRIX.md")
        row = next(line for line in matrix.splitlines() if line.startswith("| Form Trigger and n8n Form"))
        self.assertIn("| Partial |", row)
        self.assertIn("Phase 174", row)
        self.assertIn("no file or password field", row)


if __name__ == "__main__":
    unittest.main()
