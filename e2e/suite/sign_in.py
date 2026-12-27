"""The suite's sign-in: a client of the knowledge base at `E2E_GATEWAY_URL`, signed in at the issuer it trusts.

Headless, but honest: there is no password grant to call. The sign-in is the
authorization-code grant with PKCE an app runs, begun by the SDK, approved on
the issuer's own login page (`suite.login_page`), and completed by the SDK from
the address the issuer sends the person back to. No client exists at the issuer
for tests alone.

A client of a session, and not one with a token: the access token lives
minutes, and a long spec outlives it. The session renews it at the issuer.
Nothing is kept anywhere but in memory, so each sign-in is a fresh one and
leaves nothing.
"""

import asyncio
import os
from collections.abc import AsyncGenerator
from contextlib import asynccontextmanager
from typing import Final
from urllib.parse import urlsplit

import pytest
from xynolog.channels import BRIDGED_CHANNELS
from xynolog.client import XynologClient
from xynolog.http import HttpTransport, session_from_kept
from xynolog.http.oauth import begin_authorization, complete_authorization, stored_session_of
from xynolog.oauth_clients import BROWSER_CLIENT_ID
from xynolog.session import MemorySignIn
from xynolog.storage import MemoryStorage
from xynolog.timing import ClientTiming, TransportTiming
from xynolog.types import BeginAuthorizationOptions, HttpEndpoint, KbTarget

from suite.login_page import Person, approve

__all__ = ["Client", "gateway", "person", "signed_in"]

type Client = XynologClient[HttpTransport]
"""What a spec drives the stack with."""

SENT_BACK_TO: Final = "http://localhost/signed-in"
"""Where the issuer sends a person back to: the client may be sent to any
address of localhost. Nothing listens there, and nothing opens it."""


def gateway() -> HttpEndpoint:
    """The gateway of the knowledge base under test. There is no default, so that no run writes to one nobody named."""
    url = urlsplit(_required("E2E_GATEWAY_URL", "the gateway of the stack the specs drive"))
    match url.scheme:
        case "http" | "https" as protocol if url.hostname is not None:
            return HttpEndpoint(kind="http", host=url.hostname, port=url.port or {"http": 80, "https": 443}[protocol], protocol=protocol)
        case _:
            pytest.exit(f"E2E_GATEWAY_URL is no gateway's address: {url.geturl()}", returncode=pytest.ExitCode.USAGE_ERROR)


def person() -> Person:
    """Who the suite signs in as. There is no default, so that no run uses an account nobody named."""
    return Person(email=_required("E2E_EMAIL", "whom the specs sign in as"), password=_required("E2E_PASSWORD", "that person's password"))


def _required(name: str, what: str) -> str:
    value = os.environ.get(name)
    if not value:
        pytest.exit(f"{name} is not set: {what}. See e2e/README.md.", returncode=pytest.ExitCode.USAGE_ERROR)
    return value


@asynccontextmanager
async def signed_in(endpoint: HttpEndpoint, who: Person) -> AsyncGenerator[Client]:
    """A client signed in as `who`, until its live queries, its stream and its session are closed at the end."""
    timing = TransportTiming()
    pending = MemoryStorage()
    asked = BeginAuthorizationOptions(target=endpoint, redirect_uri=SENT_BACK_TO)
    page = await begin_authorization(asked, pending, timing=timing)
    sent_back = await asyncio.to_thread(approve, page, who, sent_back_to=SENT_BACK_TO)
    began, tokens = await complete_authorization(sent_back, pending, timing=timing)
    kept = MemorySignIn(stored_session_of(BROWSER_CLIENT_ID, began.issuer, tokens))
    async with session_from_kept(
        KbTarget(id="e2e", label="E2E", endpoint=endpoint),
        kept=kept,
        channels=BRIDGED_CHANNELS,
        client_timing=ClientTiming(),
        transport_timing=timing,
    ) as session:
        yield session.client
