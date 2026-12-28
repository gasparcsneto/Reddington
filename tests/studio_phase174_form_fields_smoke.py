"""A form asks for a number, a date and an e-mail address, and n8n's form pages are converted.

The in-run form (`human_input`) takes three more field types. A number is
kept as a number, a date is a day that exists written `YYYY-MM-DD`, and an
e-mail field takes one address; each is checked by the server whoever sends
the answer. An n8n Wait that resumes on a form, and an n8n Form page, become
such a form with the same questions. The published form's page is drawn by
the browser and is not exercised here beyond the schema it is handed.
"""
import json
import sqlite3
import sys
import time
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, save, step

CHECKS = 0


def check(condition, detail=None):
    global CHECKS
    assert condition, detail
    CHECKS += 1


FIELDS = [
    {"key": "amount", "label": "Amount", "field_type": "number", "required": True},
    {"key": "discount", "label": "Discount", "field_type": "number"},
    {"key": "due", "label": "Due date", "field_type": "date", "required": True},
    {"key": "shipped", "label": "Shipped on", "field_type": "date"},
    {"key": "contact", "label": "Contact", "field_type": "email", "required": True},
    {"key": "copy_to", "label": "Copy to", "field_type": "email"},
    {"key": "note", "label": "Note", "field_type": "text"},
]
RIGHT = {"amount": "1250.50", "due": "2028-02-29", "contact": "ana@example.com"}


def form(fields, **more):
    return {"id": "ask", "kind": "human_input",
            "human_input": {"title": "Order", "instructions": "Fill it in.", "fields": fields, **more}}


def after():
    # What the answer is handed on as: the number can be counted with.
    return {"id": "after", "kind": "condition", "predicate": {"op": "gt", "path": ["values", "amount"], "value": 1000}}


def start(base, workflow_id):
    return call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": workflow_id, "input": {}})["run_id"]


def task_of(base, run_id, within=15):
    began = time.monotonic()
    while time.monotonic() - began < within:
        for task in call(base, "/api/human-tasks?status=pending"):
            if task["run_id"] == run_id:
                return task
        time.sleep(0.05)
    raise AssertionError(("the form was never asked", run_id, call(base, f"/api/runs/{run_id}")))


def ended(base, run_id, within=20):
    began = time.monotonic()
    while time.monotonic() - began < within:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.05)
    raise AssertionError(("run did not end", run_id, run))


def refused(base, task, values, said):
    answer = call(base, f"/api/human-tasks/{task['id']}/respond", method="POST", status=400,
                  payload={"decision": "submit", "values": values})
    check(said in json.dumps(answer), (values, answer))
    # A refused answer answers nothing: the form is still open.
    check(call(base, f"/api/human-tasks/{task['id']}")["status"] == "pending")


def the_three_types_are_asked_and_checked(base):
    workflow_id = "p174-order"
    save(base, chain(workflow_id, [form(FIELDS), after()]))
    stored = call(base, f"/api/workflows/{workflow_id}")
    check([field["field_type"] for field in json.loads(json.dumps(stored))["workflow"]["nodes"][1]["human_input"]["fields"]]
          == ["number", "number", "date", "date", "email", "email", "text"], stored)
    run_id = start(base, workflow_id)
    task = task_of(base, run_id)
    check([(field["key"], field["field_type"]) for field in task["fields"]]
          == [(field["key"], field["field_type"]) for field in FIELDS], task["fields"])

    # Each type refuses what it is not, and says which field.
    for wrong in ("twelve", "12 apples", "1,5", "0x10", "1e999", "NaN", True, [1]):
        refused(base, task, {**RIGHT, "amount": wrong}, "field amount must be a number")
    refused(base, task, {**RIGHT, "discount": "ten percent"}, "field discount must be a number")
    for wrong in ("2027-02-29", "2028-13-01", "2028-04-31", "29/02/2028", "2028/02/29", "2028-2-9", "tomorrow", 20280229):
        refused(base, task, {**RIGHT, "due": wrong}, "field due must be a date written YYYY-MM-DD")
    refused(base, task, {**RIGHT, "shipped": "soon"}, "field shipped must be a date written YYYY-MM-DD")
    for wrong in ("ana", "ana@", "Ana <ana@example.com>", "ana@example.com, rui@example.com", "ana@example.com\r\nBcc: x@example.com"):
        refused(base, task, {**RIGHT, "contact": wrong}, "field contact must be an e-mail address")
    refused(base, task, {**RIGHT, "copy_to": "nobody"}, "field copy_to must be an e-mail address")
    # What is required is missing when it is left out, empty or blank.
    for key in ("amount", "due", "contact"):
        without = {name: value for name, value in RIGHT.items() if name != key}
        refused(base, task, without, f"missing required field {key}")
        refused(base, task, {**RIGHT, key: ""}, f"missing required field {key}")
        refused(base, task, {**RIGHT, key: "  "}, f"missing required field {key}")

    # A right answer: the number is a number from here on, the day and the address are as written.
    answer = {**RIGHT, "amount": " 1250 ", "discount": "12.50", "shipped": "", "copy_to": " rui@example.com ", "note": "fragile"}
    call(base, f"/api/human-tasks/{task['id']}/respond", method="POST", payload={"decision": "submit", "values": answer})
    run = ended(base, run_id)
    check(run["state"] == "succeeded", run)
    values = step(run, "ask")["output"]["values"]
    check(values == {"amount": 1250, "discount": 12.5, "due": "2028-02-29", "shipped": "",
                     "contact": "ana@example.com", "copy_to": "rui@example.com", "note": "fragile"}, values)
    check(type(values["amount"]) is int and type(values["discount"]) is float, values)
    # The next step compares it as the number it is: a condition counts whole
    # numbers only, and 1250 typed into a form is one. Typed into a text field it is not.
    check(step(run, "after")["chosen_port"] == "true", step(run, "after"))
    as_text = [{**field, "field_type": "text"} if field["key"] == "amount" else field for field in FIELDS]
    save(base, chain("p174-as-text", [form(as_text), after()]))
    text_run = start(base, "p174-as-text")
    call(base, f"/api/human-tasks/{task_of(base, text_run)['id']}/respond", method="POST", payload={"decision": "submit", "values": answer})
    told = ended(base, text_run)
    check(step(told, "ask")["output"]["values"]["amount"] == " 1250 " and step(told, "after")["chosen_port"] == "false", told["steps"])
    # A number field left empty is no number.
    empty_run = start(base, workflow_id)
    call(base, f"/api/human-tasks/{task_of(base, empty_run)['id']}/respond", method="POST", payload={"decision": "submit", "values": {**RIGHT, "discount": " "}})
    check(step(ended(base, empty_run), "ask")["output"]["values"]["discount"] is None)
    check(call(base, f"/api/human-tasks/{task['id']}")["status"] != "pending")


def numbers_sent_as_numbers_and_whole_numbers_stay_whole(base):
    workflow_id = "p174-count"
    fields = [{"key": "count", "label": "Count", "field_type": "number", "required": True},
              {"key": "ratio", "label": "Ratio", "field_type": "number"}]
    save(base, chain(workflow_id, [form(fields)]))
    for sent, kept in (({"count": 3, "ratio": 0.25}, {"count": 3, "ratio": 0.25}),
                       ({"count": "-7"}, {"count": -7}),
                       ({"count": "9007199254740993", "ratio": "1e3"}, {"count": 9007199254740993, "ratio": 1000.0})):
        run_id = start(base, workflow_id)
        task = task_of(base, run_id)
        call(base, f"/api/human-tasks/{task['id']}/respond", method="POST", payload={"decision": "submit", "values": sent})
        values = step(ended(base, run_id), "ask")["output"]["values"]
        check(values == kept and type(values["count"]) is int, (sent, values))


def a_value_given_beforehand(base):
    # One that is not of the field's type is refused when the workflow is saved.
    for kind, wrong in (("number", "five"), ("date", "2026-02-30"), ("email", "nobody")):
        bad = [{"key": "asked", "label": "Asked", "field_type": kind, "default_value": wrong}]
        told = call(base, "/api/workflows", method="POST", status=400,
                    payload={"workflow": chain(f"p174-bad-{kind}", [form(bad)])})
        check("invalid human_input default_value" in json.dumps(told), told)
    # A field type that does not exist is refused too: a password is not asked for in a form.
    for kind in ("password", "file", "datetime"):
        told = call(base, "/api/workflows", method="POST", status=422,
                    payload={"workflow": chain(f"p174-no-{kind}", [form([{"key": "asked", "label": "Asked", "field_type": kind}])])})
        check(f"unknown variant `{kind}`" in told and "`number`, `date`, `email`" in told, told)
    # One that is: it answers when nothing is sent, as the type it is.
    workflow_id = "p174-given"
    given = [{"key": "seats", "label": "Seats", "field_type": "number", "required": True, "default_value": "4"},
             {"key": "day", "label": "Day", "field_type": "date", "required": True, "default_value": "2027-01-15"},
             {"key": "to", "label": "To", "field_type": "email", "required": True, "default_value": "desk@example.com"}]
    save(base, chain(workflow_id, [form(given)]))
    run_id = start(base, workflow_id)
    task = task_of(base, run_id)
    check([field.get("default_value") for field in task["fields"]] == ["4", "2027-01-15", "desk@example.com"], task["fields"])
    call(base, f"/api/human-tasks/{task['id']}/respond", method="POST", payload={"decision": "submit", "values": {}})
    values = step(ended(base, run_id), "ask")["output"]["values"]
    check(values == {"seats": 4, "day": "2027-01-15", "to": "desk@example.com"} and type(values["seats"]) is int, values)


def the_older_types_are_as_they_were(base):
    workflow_id = "p174-older"
    older = [{"key": "notes", "label": "Notes", "field_type": "textarea", "required": True},
             {"key": "plan", "label": "Plan", "field_type": "select", "options": ["basic", "pro"]},
             {"key": "agree", "label": "Agree", "field_type": "boolean"},
             {"key": "code", "label": "Code", "field_type": "text"}]
    save(base, chain(workflow_id, [form(older)]))
    run_id = start(base, workflow_id)
    task = task_of(base, run_id)
    refused(base, task, {"notes": "", "plan": "basic"}, "missing required field notes")
    refused(base, task, {"notes": "ok", "plan": "gold"}, "field plan must match a select option")
    refused(base, task, {"notes": "ok", "agree": "yes"}, "field agree must be a boolean")
    # A text field still takes anything as text: a number sent to it is text.
    call(base, f"/api/human-tasks/{task['id']}/respond", method="POST",
         payload={"decision": "submit", "values": {"notes": "ok", "plan": "pro", "agree": True, "code": 42}})
    values = step(ended(base, run_id), "ask")["output"]["values"]
    check(values == {"notes": "ok", "plan": "pro", "agree": True, "code": "42"}, values)


def an_n8n_form_page_is_converted_and_can_be_answered(base):
    def node(kind, name, parameters):
        return {"name": name, "type": f"n8n-nodes-base.{kind}", "typeVersion": 1, "position": [0, 0], "parameters": parameters}
    export = {"name": "Intake", "nodes": [
        node("formTrigger", "Order form", {"formTitle": "Order", "formFields": {"values": [
            {"fieldLabel": "Quantity", "fieldType": "number", "requiredField": True},
            {"fieldLabel": "Size", "fieldType": "dropdown", "fieldOptions": {"values": [{"option": "S"}, {"option": "M"}]}},
            {"fieldLabel": "Card", "fieldType": "password"}]}}),
        node("wait", "Ask the customer", {"resume": "form", "formTitle": "Delivery", "formDescription": "Where and when?", "formFields": {"values": [
            {"fieldLabel": "Street", "requiredField": True},
            {"fieldLabel": "Parcels", "fieldType": "number", "requiredField": True},
            {"fieldLabel": "Deliver on", "fieldType": "date", "requiredField": True},
            {"fieldLabel": "E-mail", "fieldType": "email"},
            {"fieldLabel": "Speed", "fieldType": "dropdown", "fieldOptions": {"values": [{"option": "Normal"}, {"option": "Express"}]}},
            {"fieldLabel": "Door code", "fieldType": "password"},
            {"fieldLabel": "Photo", "fieldType": "file"}]}}),
        node("form", "One more page", {"formFields": {"values": [{"fieldLabel": "Anything else", "fieldType": "textarea"}]}})],
        "connections": {"Order form": {"main": [[{"node": "Ask the customer", "type": "main", "index": 0}]]},
                        "Ask the customer": {"main": [[{"node": "One more page", "type": "main", "index": 0}]]}}}
    saved = call(base, "/api/integrations/n8n/convert", method="POST",
                 payload={"workflow": export, "save": True, "workflow_id": "p174-intake"})
    report = saved["report"]
    check(report["valid"] is True and saved["saved"]["workflow_id"] == "p174-intake", report)
    said = {item["node"]: " | ".join(other["reason"] for other in report["pending"] if other["node"] == item["node"]) for item in report["pending"]}
    check("by these keys and not by their labels: street, parcels, deliver_on, e_mail, speed" in said["Ask the customer"], said)
    check("2 form field(s) were left out" in said["Ask the customer"] and "1 second wait" not in said["Ask the customer"], said)
    check("answered in the Studio and not on a public page" in said["One more page"], said)
    # The trigger's form is the workflow published as a form app: the report gives the schema to publish it with.
    schema = {"fields": [{"name": "quantity", "label": "Quantity", "type": "number", "required": True},
                         {"name": "size", "label": "Size", "type": "select", "required": False, "options": ["S", "M"]}]}
    check("publish the workflow as a form app with this input schema" in said["Order form"], said)
    told = said["Order form"]
    check(json.loads(told[told.index('{"fields"'):told.rindex("}") + 1].split(" | ")[0]) == schema, told)
    check("Card" not in json.dumps(report) and "Door code" not in json.dumps(report), report)
    # Published with that schema, the page is handed it as written.
    app = call(base, "/api/workflows/p174-intake/publish", method="POST", status=201, payload={
        "slug": "p174-intake", "title": "Intake", "mode": "form", "input_schema": schema})
    page = call(base, "/app/p174-intake")
    check(app["slug"] == "p174-intake" and app["input_schema"] == schema, app)
    check("quantity" in page and "select" in page and "options" in page, page[:400])

    # The converted workflow runs, and its two pages are asked one after the other.
    workflow = call(base, "/api/workflows/p174-intake")["workflow"]
    kinds = {node["id"]: node["kind"] for node in workflow["nodes"]}
    check(kinds == {"order-form": "trigger", "ask-the-customer": "human_input", "one-more-page": "human_input"}, kinds)
    workflow["permission_mode"] = "full_access"
    save(base, workflow, expected_revision=1)
    run_id = start(base, "p174-intake")
    first = task_of(base, run_id)
    check(first["node_id"] == "ask-the-customer" and first["title"] == "Delivery", first)
    refused(base, first, {"street": "Rua A", "parcels": "two", "deliver_on": "2027-03-01"}, "field parcels must be a number")
    refused(base, first, {"street": "Rua A", "parcels": 2, "deliver_on": "01/03/2027"}, "field deliver_on must be a date")
    refused(base, first, {"street": "Rua A", "parcels": 2, "deliver_on": "2027-03-01", "speed": "Overnight"}, "must match a select option")
    call(base, f"/api/human-tasks/{first['id']}/respond", method="POST", payload={
        "decision": "submit", "values": {"street": "Rua A", "parcels": "2", "deliver_on": "2027-03-01", "e_mail": "", "speed": "Express"}})
    second = task_of(base, run_id)
    check(second["node_id"] == "one-more-page" and second["id"] != first["id"], second)
    call(base, f"/api/human-tasks/{second['id']}/respond", method="POST", payload={"decision": "submit", "values": {"anything_else": "no"}})
    run = ended(base, run_id)
    check(run["state"] == "succeeded", run)
    first_values = step(run, "ask-the-customer")["output"]["values"]
    check(first_values == {"street": "Rua A", "parcels": 2, "deliver_on": "2027-03-01", "e_mail": "", "speed": "Express"}, first_values)
    # The second page is handed the first page's answers and adds its own.
    check(step(run, "one-more-page")["output"]["values"] == {"anything_else": "no"}, step(run, "one-more-page")["output"])


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "forms.sqlite"
        with launch(binary, database) as base:
            the_three_types_are_asked_and_checked(base)
            numbers_sent_as_numbers_and_whole_numbers_stay_whole(base)
            a_value_given_beforehand(base)
            the_older_types_are_as_they_were(base)
            an_n8n_form_page_is_converted_and_can_be_answered(base)
        # No change to the database's layout.
        with closing(sqlite3.connect(database)) as connection:
            check(connection.execute("PRAGMA user_version").fetchone()[0] == 72)
    print(f"phase 174 form fields smoke passed ({CHECKS} checks)")


if __name__ == "__main__":
    sys.exit(main())
