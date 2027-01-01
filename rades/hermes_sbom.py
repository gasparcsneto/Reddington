"""Describe the verified assembly inputs without claiming transitive native coverage."""

from email import policy
from email.parser import BytesParser
import json
import zipfile

from rades.hermes_sources import canonical_name


def read_wheel_metadata(path, source_id):
    with zipfile.ZipFile(path) as archive:
        entries = [entry for entry in archive.infolist() if entry.filename.endswith(".dist-info/METADATA")]
        if len(entries) != 1 or entries[0].file_size > 1024 * 1024:
            raise ValueError("wheel metadata unavailable")
        metadata = BytesParser(policy=policy.default).parsebytes(archive.read(entries[0]))
    names, versions = metadata.get_all("Name", []), metadata.get_all("Version", [])
    if len(names) != 1 or len(versions) != 1 or "wheel-" + canonical_name(names[0]) != source_id:
        raise ValueError("wheel metadata identity mismatch")
    return metadata


def wheel_metadata(path, source_id):
    metadata = read_wheel_metadata(path, source_id)
    return metadata["Name"], metadata["Version"], [
        {"name": "reddington:wheel:" + header, "value": entry}
        for header in ("Requires-Dist", "License-Expression", "License-File")
        for entry in metadata.get_all(header, [])
    ]


def write(output, manifest, archive, sources, paths, runtime_versions):
    components = []
    for source in sources:
        identity = source["id"]
        if identity.startswith("wheel-"):
            name, version, declared = wheel_metadata(paths[identity], identity)
        else:
            name, version, declared = identity, runtime_versions[identity], []
        components.append({
            "type": "file" if identity == "gguf" else "library",
            "bom-ref": identity,
            "name": name,
            "version": version,
            "hashes": [{"alg": "SHA-256", "content": source["sha256"]}],
            "externalReferences": [{"type": "distribution", "url": source["url"]}],
            "properties": declared,
        })
    summary = {
        "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": {"component": {
            "type": "application", "bom-ref": "bundle", "name": "Hermes qualification candidate",
            "hashes": [{"alg": "SHA-256", "content": archive}],
            "properties": [{"name": "reddington:manifest_sha256", "value": manifest}],
        }},
        "components": components,
        "compositions": [{"aggregate": "incomplete", "assemblies": ["bundle"]}],
    }
    with output.open("x", encoding="utf-8") as stream:
        json.dump(summary, stream, sort_keys=True, separators=(",", ":"))
        stream.write("\n")
    return len(components)
