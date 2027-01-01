"""Verify a time-bounded GitHub-authenticated administrative review record."""

from datetime import datetime, timedelta, timezone
import json

MARKER = "RADES-HERMES-ADMIN-ATTESTATION v1\n"
MAX_AGE = timedelta(minutes=15)
MAX_BODY = 12_288
OWNER = "gasparcsneto"
OWNER_ID = 332136256


class InvalidAttestation(ValueError):
    """A fixed reason that is safe to print in an Actions log."""


def timestamp(value):
    parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    if parsed.utcoffset() is None:
        raise ValueError("timestamp_without_offset")
    return parsed.astimezone(timezone.utc)


def unique_object(fields):
    result = dict(fields)
    if len(result) != len(fields):
        raise ValueError("duplicate_attestation_field")
    return result


def render(binding, policies, bypass):
    attestation = {"binding": binding, "policies": policies, "bypass_actors": bypass}
    return MARKER + json.dumps(attestation, sort_keys=True, separators=(",", ":"))


def matching_attestation(comments, binding, now, run_created):
    matches = []
    for comment in comments:
        user = comment.get("user") or {}
        body = comment.get("body") or ""
        if (user.get("login") != OWNER or user.get("id") != OWNER_ID or user.get("type") != "User"
                or comment.get("author_association") != "OWNER" or not body.startswith(MARKER)):
            continue
        try:
            if len(body.encode()) > MAX_BODY:
                raise ValueError("attestation_size")
            record = json.loads(body[len(MARKER):], object_pairs_hook=unique_object)
            if not isinstance(record, dict) or record.get("binding") != binding:
                continue
            created = timestamp(comment["created_at"])
            updated = timestamp(comment["updated_at"])
        except (KeyError, TypeError, ValueError) as error:
            raise InvalidAttestation("administrative_attestation_invalid") from error
        if now - created > MAX_AGE:
            continue
        if (created != updated or created < run_created or created - now > timedelta(seconds=15)
                or type(comment.get("id")) is not int or comment["id"] <= 0
                or set(record) != {"binding", "policies", "bypass_actors"}):
            raise InvalidAttestation("administrative_attestation_invalid")
        matches.append((record, comment["id"]))
    if len(matches) > 1:
        raise InvalidAttestation("administrative_attestation_ambiguous")
    return matches[0] if matches else None


def verify_policies(record, policies, observed_bypass, required_bypass):
    if record["bypass_actors"] != required_bypass:
        raise InvalidAttestation("administrative_attestation_policy_mismatch_bypass")
    recorded = record["policies"]
    if not isinstance(recorded, dict) or set(recorded) != set(policies):
        raise InvalidAttestation("administrative_attestation_policy_mismatch")
    for scope in ("ruleset", "environments"):
        if recorded[scope] != policies[scope]:
            raise InvalidAttestation(f"administrative_attestation_policy_mismatch_{scope}")
    if observed_bypass is not None and observed_bypass != record["bypass_actors"]:
        raise InvalidAttestation("administrative_attestation_bypass_mismatch")
