"""The bridge: where it forwards to, and that the command's words and status pass through it."""

import asyncio
import sys
from collections.abc import AsyncGenerator
from contextlib import asynccontextmanager
from textwrap import dedent

import pytest

from suite.localhost_bridge import bridged, forwarded, mac_of

ROUTES = """\
Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
eth0\t0040A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0
eth0\t00000000\t0140A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0
"""

ASKING = dedent("""
    import socket, sys
    with socket.create_connection(("127.0.0.1", int(sys.argv[1]))) as asked:
        try:
            asked.sendall(b"who is there?")
            asked.shutdown(socket.SHUT_WR)
            answer = b"".join(iter(lambda: asked.recv(4096), b""))
        except OSError:  # Closed before it had asked, or with the question unread.
            answer = b""
    sys.exit(3 if answer == b"who is there? the gateway" else 4 if answer == b"" else 5)
""")
"""Asks a port of localhost, and ends with 3 when the gateway answered, 4 when nobody did."""

LEAVING = (
    dedent("""
    import socket, sys
    with socket.create_connection(("127.0.0.1", int(sys.argv[1]))) as asked:
        asked.sendall(b"who is there?")
""")
    + ASKING
)
"""Asks a port of localhost and leaves before the answer, then asks again as `ASKING` does."""

INTERRUPTING = dedent("""
    import os, signal, socket, sys, time
    with socket.create_connection(("127.0.0.1", int(sys.argv[1]))) as asked:
        asked.shutdown(socket.SHUT_WR)
        asked.recv(4096)
    try:
        os.kill(os.getppid(), signal.SIGINT)
        time.sleep(50)
    except KeyboardInterrupt:
        sys.exit(7)
""")
"""Interrupts whoever runs it, once the gateway has answered, and ends with 7 when it is interrupted itself."""


@asynccontextmanager
async def gateway() -> AsyncGenerator[int]:
    """A gateway that says who it is once it has heard everything, at the port given."""

    async def answer(near: asyncio.StreamReader, nearer: asyncio.StreamWriter) -> None:
        nearer.write(await near.read() + b" the gateway")
        nearer.close()

    async with await asyncio.start_server(answer, "127.0.0.1", 0) as server:
        yield server.sockets[0].getsockname()[1]


async def unused_port() -> int:
    async with await asyncio.start_server(lambda _near, nearer: nearer.close(), "127.0.0.1", 0) as server:
        port: int = server.sockets[0].getsockname()[1]
    return port


def test_a_gateway_is_forwarded_to_where_containers_reach_it() -> None:
    assert forwarded(4010) == {24100: 24100, 4010: 14010}


def test_the_mac_is_where_the_default_route_goes() -> None:
    assert mac_of(ROUTES) == "192.168.64.1"


def test_a_container_with_no_default_route_is_an_error() -> None:
    with pytest.raises(ValueError, match="no default route"):
        mac_of("".join(ROUTES.splitlines(keepends=True)[:2]))


async def test_a_command_reaches_the_gateway_at_localhost_and_its_status_is_the_bridges() -> None:
    here = await unused_port()
    async with gateway() as there:
        assert await bridged([sys.executable, "-c", ASKING, str(here)], {here: there}, "127.0.0.1") == 3


async def test_a_command_that_leaves_before_the_answer_is_no_error() -> None:
    here = await unused_port()
    async with gateway() as there:
        # Once the second question is answered, the first is over. anyio fails a test for an error nobody handled.
        assert await bridged([sys.executable, "-c", LEAVING, str(here)], {here: there}, "127.0.0.1") == 3


async def test_an_interruption_is_passed_on_and_the_commands_status_is_still_the_bridges() -> None:
    here = await unused_port()
    async with gateway() as there:
        assert await bridged([sys.executable, "-c", INTERRUPTING, str(here)], {here: there}, "127.0.0.1") == 7


async def test_a_port_nobody_answers_at_closes_and_says_so(capsys: pytest.CaptureFixture[str]) -> None:
    here, there = await unused_port(), await unused_port()
    assert await bridged([sys.executable, "-c", ASKING, str(here)], {here: there}, "127.0.0.1") == 4
    assert f"127.0.0.1:{there} does not answer" in capsys.readouterr().err
