"""Compile the reviewed partial-parity catalog and compare integrated matrix revisions."""

import argparse
from collections import Counter
import json
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
MATRIX = "docs/PARITY_MATRIX.md"
RADES = ROOT / "docs" / "rades"
PLATFORMS = {"n8n": "N", "Cloudroom": "C", "Hermes Agent": "H"}
STATUS = ("Has", "Partial", "Missing", "Not planned", "Unverified")
MILESTONES = [75, 100, 125, 150, 175, 200]
AUDIT_BASE = "eea7cdc731820de867e5ef79ce87a682de36e6e4"
ORDER = ("runtime", "execution", "agents", "security", "canvas", "integrations", "files", "api", "admin")
RISKS = {
    "runtime": "Incompatibilidade de documentos, concorrência ou efeitos externos repetidos",
    "execution": "Admissão indevida, estado perdido no reinício ou repetição de efeitos",
    "agents": "Escopo de contexto, ferramentas ou orçamento ampliado por configuração mutável",
    "security": "Elevação de privilégio ou vazamento de credenciais, contexto e auditoria",
    "canvas": "Perda de dados, mudanças de comportamento de revisões antigas ou quebra de acessibilidade",
    "integrations": "Dependência externa, rede sem autorização ou semântica de entrega divergente",
    "files": "Exposição entre workspaces, violação de caminho, retenção ou uso excessivo de recursos",
    "api": "Quebra de contrato, autorização mal aplicada ou incompatibilidade em clientes antigos",
    "admin": "Erro de provisionamento, falsa evidência de qualificação ou dados sensíveis em diagnóstico",
}
GATES = {
    "candidate-reservation": "Exige elegibilidade e reserva da cadeia preservada no preflight autorizado",
    "canvas-coordination": "Preservar seleção e área de transferência de outras frentes até coordenação",
    "cloud-hosts": "Hosts independentes e conectividade privada compatíveis com Cloud Only",
    "gpu-real": "Uso real de GPU e provider ainda depende de autorização do proprietário",
    "harness-real": "Qualificação de harness real ainda depende do gate de autorização correspondente",
    "hermes-cgroup": "Bundle aprovado, delegação cgroup v2, turno real, cancelamento e recuperação",
    "jwt-dependency": "Dependência de chave pública aguarda autorização do proprietário",
    "postgres-multihost": "Gate original H1–H7 em hosts independentes autorizados",
    "provider-qualification": "Qualificação integral exige acessos e ambientes de fornecedor autorizados",
    "redaction-owner": "A interface de ocultação de dados exige decisão prévia do proprietário",
    "sandbox": "Qualificação real do isolamento e limites do ambiente de execução",
    "secret-storage": "Entrada e dependências criptográficas de credenciais exigem autorização",
}
# Direct mappings reviewed against the added changelog headings and code paths.
# A match means someone should inspect the patch. It does not authorize reuse.
CANDIDATES = {
    172: "N06 N07 H10 H31", 173: "N06 N07 H10 H31", 174: "N06 N07 H10 H31",
    175: "H15", 176: "H15 H21", 177: "H21 C14", 178: "H21", 179: "H29 H28",
    180: "H05 H29 N04", 181: "N44 N29", 182: "N51 N54 H42", 183: "N05",
    184: "N05", 185: "N05", 186: "N47 H38 C27", 187: "N47 C27 C13", 188: "N05",
    189: "N05", 190: "N05 N44", 191: "N05", 192: "N05", 193: "N05", 194: "N05",
    195: "N05 N29", 196: "N05", 197: "N05", 198: "N05", 199: "N10", 200: "N10",
    201: "N10", 202: "N14 C10", 203: "N37 H18", 204: "N37 H18", 205: "N37 H18",
    206: "N51 N54 H42", 207: "H14", 208: "H14 H34 C02", 209: "C02 C07 H34",
    210: "N51 N54 H42", 211: "N11", 212: "N11 H39", 213: "N11 H39", 214: "H39",
    215: "H39", 216: "N37 H18 H39", 217: "N47 H39", 218: "N15", 219: "N05 N29",
    220: "N05", 221: "N05", 222: "N05 N29 N44", 223: "N29 N44", 224: "N44 H39",
    225: "N11 N44", 226: "H40 N44",
}


def git(*arguments):
    return subprocess.check_output(["git", *arguments], cwd=ROOT, text=True)


def matrix(sha):
    platform = None
    category = None
    index = 0
    entries = []
    for number, line in enumerate(git("show", f"{sha}:{MATRIX}").splitlines(), 1):
        if line.startswith("## "):
            candidate = line[3:]
            platform = candidate if candidate in PLATFORMS else None
            index = 0
        elif platform and line.startswith("### "):
            category = line[4:]
        elif platform and line.startswith("|"):
            columns = [column.strip() for column in re.split(r"(?<!\\)\|", line)[1:-1]]
            if len(columns) != 4 or columns[1] not in STATUS:
                continue
            title, status, evidence, notes = columns
            if status == "Partial":
                index += 1
            entries.append({"platform": platform, "category": category, "title": title,
                            "status": status, "line": number, "evidence": evidence,
                            "matrix_notes": notes, "index": index if status == "Partial" else None})
    return entries


def totals(entries):
    scope = {name: [entry for entry in entries if entry["platform"] == name] for name in PLATFORMS}
    scope["total"] = entries
    result = {}
    for name, rows in scope.items():
        tally = Counter(row["status"] for row in rows)
        result[name] = {"cataloged": len(rows), **{status: tally[status] for status in STATUS},
                        "percent_complete": round(100 * tally["Has"] / len(rows), 2) if rows else 0}
    return result


def candidate_catalog():
    inventory = json.loads((RADES / "evidence" / "studio-172r-226r-inventory.json").read_text())
    phases = []
    for phase in inventory["phases"]:
        number = phase["phase"]
        diff = git("diff", "--unified=0", phase["parent"], phase["sha"], "--", "CHANGELOG.md",
                   "docs/CONSOLIDATION_STUDIO_GUIDE.md")
        heading = next(line.lstrip("+# ") for line in diff.splitlines() if line.startswith("+#"))
        phases.append({"phase": number, "sha": phase["sha"], "heading": heading,
                       "candidate_rows": CANDIDATES[number].split(),
                       "review_state": "review_scope_and_reserve_before_reuse",
                       "previous_evidence": "studio-172r-226r-inventory.json"})
    if sorted(p["phase"] for p in phases) != list(range(172, 227)):
        raise ValueError("Expected the exact 55 preserved candidates")
    return phases


def manifest(sha):
    if sha != AUDIT_BASE:
        raise ValueError("The reviewed IDs are anchored to the audit baseline. Use --compare for a later SHA.")
    entries = matrix(sha)
    tracked = set(git("ls-tree", "-r", "--name-only", sha).splitlines())
    notes = {}
    for line in (RADES / "studio-parity-closure-notes.tsv").read_text().splitlines():
        key, area, complexity, after, gate, gap, proof = line.split("|")
        if key in notes:
            raise ValueError(f"Duplicate review record {key}")
        notes[key] = (area, complexity, after.replace(",", " ").split(), gate, gap, proof)
    candidates = candidate_catalog()
    reviews = []
    for entry in entries:
        if entry["status"] != "Partial":
            continue
        key = f"{PLATFORMS[entry['platform']]}{entry['index']:02}"
        area, complexity, after, gate, gap, proof = notes.pop(key)
        if gate and gate not in GATES:
            raise ValueError(f"Unknown review gate {gate} in {key}")
        paths = re.findall(r"`((?:src|web|tests|integrations|docs)/[^`\s]+)`", entry["evidence"] + " " + entry["matrix_notes"])
        paths = sorted({path.rstrip(",.") for path in paths})
        reviews.append({"id": f"PARITY-{key}", "platform": entry["platform"], "title": entry["title"],
                        "category": entry["category"], "area": area, "review": "documental",
                        "matrix_line": entry["line"], "matrix_status": entry["status"],
                        "implemented_evidence": entry["evidence"],
                        "implemented_and_current_limitations": entry["matrix_notes"],
                        "missing_capabilities": gap, "files_confirmed": [p for p in paths if p in tracked],
                        "paths_not_confirmed": [p for p in paths if p not in tracked],
                        "dependencies": [f"PARITY-{parent}" for parent in after],
                        "gate": gate or None, "risk": RISKS[area], "complexity": complexity,
                        "acceptance": proof,
                        "required_tests": f"Aceitação dirigida: {proof} Mais regressão integral e duas CIs no SHA candidato.",
                        "preserved_candidates": [p["phase"] for p in candidates if key in p["candidate_rows"]]})
    if notes:
        raise ValueError(f"Notes missing a matrix row: {', '.join(notes)}")
    waiting = {row["id"] for row in reviews if row["gate"]}
    while True:
        blocked = {row["id"] for row in reviews if set(row["dependencies"]) & waiting}
        if blocked <= waiting:
            break
        waiting.update(blocked)
    tasks = []
    for row in reviews:
        if row["id"] in waiting:
            row["eligibility"] = "gate_or_dependency_unavailable"
            continue
        row["eligibility"] = "pending_review_and_reservation"
        priority = ORDER.index(row["area"]) * 10 + {"baixa": 1, "media": 2, "alta": 3}[row["complexity"]]
        if row["id"] == "PARITY-H13":
            priority = 1  # Closes one row through the two existing Studio entry points.
        tasks.append({"id": row["id"], "title": row["title"], "role": "engineering",
                      "priority": priority, "after": row["dependencies"],
                      "acceptance": row["acceptance"] + " Validar o SHA, integrar e só então atualizar a matriz."})
    return {"objective": "Concluir verticalmente as funcionalidades parciais do Studio",
            "baseline_sha": sha, "status": totals(entries), "milestones": MILESTONES,
            "tasks": sorted(tasks, key=lambda task: (task["priority"], task["id"])),
            "deferred": sorted(waiting), "audit": reviews, "preserved_chain": candidates}


def changes(old, new):
    before = {(row["platform"], row["title"]): row["status"] for row in old}
    results = {"partial_to_complete": [], "missing_to_partial": [], "missing_to_complete": [], "regressions": []}
    after = {(row["platform"], row["title"]) for row in new}
    results["catalog_added"] = sorted(after - before.keys())
    results["catalog_removed"] = sorted(before.keys() - after)
    rank = {"Missing": 0, "Partial": 1, "Has": 2}
    transitions = {("Partial", "Has"): "partial_to_complete", ("Missing", "Partial"): "missing_to_partial",
                   ("Missing", "Has"): "missing_to_complete"}
    for row in new:
        old_state = before.get((row["platform"], row["title"]))
        new_state = row["status"]
        change = transitions.get((old_state, new_state))
        if old_state in rank and new_state in rank and rank[old_state] > rank[new_state]:
            change = "regressions"
        if change:
            results[change].append({"platform": row["platform"], "title": row["title"],
                                    "previous": old_state, "current": new_state})
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default=AUDIT_BASE)
    parser.add_argument("--compare")
    args = parser.parse_args()
    sha = git("rev-parse", "--verify", f"{args.base}^{{commit}}").strip()
    if args.compare:
        compared = git("rev-parse", "--verify", f"{args.compare}^{{commit}}").strip()
        old, new = matrix(sha), matrix(compared)
        result = {"baseline_sha": sha, "compared_sha": compared, "status": totals(new),
                  **changes(old, new)}
    else:
        result = manifest(sha)
    print(json.dumps(result, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
