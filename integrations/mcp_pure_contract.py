"""Wire contract for the bundled, deterministic MCP preview fixture."""

TOOL = "fixture.text_preview"
MAX_TEXT = 1024
MAX_PREVIEW = 80

DESCRIPTOR = {
    "name": TOOL,
    "inputSchema": {
        "type": "object",
        "properties": {
            "text": {"type": "string", "minLength": 1, "maxLength": MAX_TEXT},
            "limit": {"type": "integer", "minimum": 1, "maximum": MAX_PREVIEW},
        },
        "required": ["text", "limit"],
        "additionalProperties": False,
    },
    "outputSchema": {
        "type": "object",
        "properties": {
            "preview": {"type": "string", "minLength": 1, "maxLength": MAX_PREVIEW},
            "truncated": {"type": "boolean"},
        },
        "required": ["preview", "truncated"],
        "additionalProperties": False,
    },
}


def valid_text(value, upper):
    if not isinstance(value, str) or not 1 <= len(value) <= upper:
        return False
    try:
        value.encode("utf-8")
    except UnicodeEncodeError:
        return False
    return True


def validate_arguments(arguments):
    if (
        not isinstance(arguments, dict)
        or set(arguments) != {"text", "limit"}
        or not valid_text(arguments["text"], MAX_TEXT)
        or type(arguments["limit"]) is not int
        or not 1 <= arguments["limit"] <= MAX_PREVIEW
    ):
        raise ValueError("invalid arguments for the pinned preview schema")


def validate_result(result, limit):
    if (
        not isinstance(result, dict)
        or set(result) != {"preview", "truncated"}
        or not valid_text(result["preview"], limit)
        or type(result["truncated"]) is not bool
    ):
        raise ValueError("invalid result for the pinned preview schema")
