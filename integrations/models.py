"""Model contracts shared by operator-run adapters."""
from dataclasses import dataclass
from typing import Callable, Protocol

from integrations.acp import Client, MAX_PROMPT_BYTES


@dataclass(frozen=True)
class Capabilities:
    streaming: bool
    tool_events: bool
    # The adapter can enforce bytes even when the model's token window is unknown.
    input_bytes: int
    context_tokens: int | None = None


class Provider(Protocol):
    capabilities: Capabilities

    def prompt(self, text: str, observer: Callable[[dict], None]) -> dict: ...

    def cancel(self) -> None: ...


class AcpProvider:
    capabilities = Capabilities(streaming=True, tool_events=True, input_bytes=MAX_PROMPT_BYTES)

    def __init__(self, client: Client):
        self.client = client

    def prompt(self, text, observer):
        return self.client.prompt(text, observer)

    def cancel(self):
        self.client.cancel()


class ModelRouter:
    """Select one operator-configured route. Never retry on another provider."""

    def __init__(self, providers: dict[str, Provider], routes: dict[str, str]):
        if set(routes.values()) - providers.keys():
            raise ValueError("model route references an unconfigured provider")
        self._providers = dict(providers)
        self._routes = dict(routes)

    def select(self, profile: str) -> Provider:
        if profile not in self._routes:
            raise ValueError("profile has no configured model route")
        return self._providers[self._routes[profile]]
