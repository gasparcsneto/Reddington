"""Check the dependency closure of the Linux CPython text-only ACP candidate."""

from dataclasses import dataclass
from pathlib import Path
import re
import sys
import tomllib

from rades.hermes_sbom import read_wheel_metadata
from rades.hermes_sources import canonical_name

TEXT_PROFILE = "acp-text-v1"
FULL_PROFILE = "full-v1"
EXCLUDED_WHEELS = frozenset({"browser-harness", "fetch-use", "firecrawl-anydoc"})
CORE_EXCEPTIONS = frozenset({"browser-harness", "firecrawl-anydoc"})
# The declared ACP and MCP extras are present. The capsule config leaves every
# toolset empty and connects no MCP servers.
ENABLED_EXTRAS = ("acp", "mcp")
TARGET = {
    "implementation_name": "cpython", "implementation_version": "3.14.10",
    "os_name": "posix", "platform_machine": "x86_64", "platform_release": "",
    "platform_system": "Linux", "platform_version": "", "python_full_version": "3.14.10",
    "platform_python_implementation": "CPython", "python_version": "3.14", "sys_platform": "linux",
}
UNPINNED_MARKER = re.compile(r"\bplatform_(?:release|version)\b")


class ProfileError(ValueError):
    """Candidate cannot be assembled for the declared scope."""


@dataclass(frozen=True)
class Distribution:
    version: str
    extras: frozenset[str]
    requirements: tuple


def select_sources(records, profile):
    if profile == FULL_PROFILE:
        return records
    if profile != TEXT_PROFILE:
        raise ProfileError("unknown_profile")
    excluded = {"wheel-" + name for name in EXCLUDED_WHEELS}
    if not excluded <= {row["id"] for row in records}:
        raise ProfileError("profile_sources_changed")
    return [row for row in records if row["id"] not in excluded]


def applies(requirement, extra):
    if requirement.marker is None:
        return True
    # Linux hosted runners are not Android. The upstream relay marker
    # distinguishes that platform, without constraining its kernel version.
    marker = str(requirement.marker).replace('"android" not in platform_release', "")
    if UNPINNED_MARKER.search(marker):
        raise ProfileError("unqualified_dependency_marker")
    return requirement.marker.evaluate({**TARGET, "extra": extra})


def dependency_closure(distributions, core, extras):
    if EXCLUDED_WHEELS & distributions.keys():
        raise ProfileError("excluded_distribution_present")
    checked_exceptions = set()
    pending = []
    for requirement in core:
        if not applies(requirement, ""):
            continue
        name = canonical_name(requirement.name)
        if name in CORE_EXCEPTIONS:
            checked_exceptions.add(name)
        else:
            pending.append(requirement)
    if checked_exceptions != CORE_EXCEPTIONS:
        raise ProfileError("profile_roots_changed")
    for extra, requirements in extras.items():
        pending.extend(requirement for requirement in requirements if applies(requirement, extra))

    visited = {(name, "") for name in distributions}
    for distribution in distributions.values():
        # No retained wheel advertises even a conditional dependency on an
        # omitted wheel. This guards against future accidental feature enablement.
        if any(canonical_name(requirement.name) in EXCLUDED_WHEELS
               for requirement in distribution.requirements):
            raise ProfileError("excluded_transitive_dependency")
        pending.extend(requirement for requirement in distribution.requirements if applies(requirement, ""))
    while pending:
        requirement = pending.pop()
        name = canonical_name(requirement.name)
        distribution = distributions.get(name)
        if (distribution is None or requirement.url is not None
                or not requirement.specifier.contains(distribution.version, prereleases=True)):
            raise ProfileError("unsatisfied_profile_dependency")
        for requested in requirement.extras:
            extra = canonical_name(requested)
            if extra not in distribution.extras:
                raise ProfileError("unknown_profile_dependency_extra")
            if (name, extra) not in visited:
                visited.add((name, extra))
                pending.extend(child for child in distribution.requirements if applies(child, extra))


def verify_text_profile(project_root, artifacts):
    # Use the reviewed, digest-checked pure Python packaging wheel as a build
    # parser. Neither the interpreter nor any module from the candidate runs.
    parser_wheel = artifacts["wheel-packaging"].resolve(strict=True)
    sys.path.insert(0, str(parser_wheel))
    try:
        import packaging
        if not Path(packaging.__file__).is_relative_to(parser_wheel):
            raise ProfileError("unverified_packaging_parser")
        from packaging.requirements import Requirement
        from packaging.specifiers import SpecifierSet
        from packaging.version import Version

        project = tomllib.loads((project_root / "pyproject.toml").read_text(encoding="utf-8"))["project"]
        if not SpecifierSet(project["requires-python"]).contains(TARGET["python_full_version"]):
            raise ProfileError("unqualified_profile_python")
        core = tuple(map(Requirement, project["dependencies"]))
        extras = {name: tuple(map(Requirement, project["optional-dependencies"][name]))
                  for name in ENABLED_EXTRAS}
        distributions = {}
        for identity, path in artifacts.items():
            if not identity.startswith("wheel-"):
                continue
            metadata = read_wheel_metadata(path, identity)
            name = canonical_name(metadata["Name"])
            distributions[name] = Distribution(
                str(Version(metadata["Version"])),
                frozenset(map(canonical_name, metadata.get_all("Provides-Extra", []))),
                tuple(map(Requirement, metadata.get_all("Requires-Dist", []))),
            )
        dependency_closure(distributions, core, extras)
    finally:
        sys.path.remove(str(parser_wheel))
