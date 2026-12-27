"""Runs a command in a container of Apple's `container`, with the stack at its localhost.

    python -m suite.localhost_bridge <command> [<argument>...]

Under Docker and Podman the suite's container shares the host's network, so
the gateway and the worker's health are at its localhost. Apple's `container`
has no such network. So this listens at the container's localhost for as long
as the command runs, and forwards each port to where a container reaches it:
on the address the Mac has on the containers' network, which is where a
container's default route goes.

The gateway listens for a person on the Mac's own loopback, which no container
reaches, and for containers on that address at its port and 10000. Its port is
the knowledge base's own, since a second one on a machine has the next block of
ports, so it is the one `E2E_GATEWAY_URL` names. The launcher's tests hold
`forwarded` to the launcher's own ports (`internal/launcher/exposure_test.go`
of xynolog/cli).

A sign-in needs none of this: the issuer the gateway names is on that address
already.
"""

import asyncio
import errno
import signal
import sys
from collections.abc import Awaitable, Callable, Mapping, Sequence
from ipaddress import IPv4Address
from pathlib import Path

import pytest

from suite.sign_in import gateway

__all__ = ["bridged", "forwarded", "mac_of"]


def forwarded(gateway: int) -> Mapping[int, int]:
    """Each port of localhost, and the port of the Mac's address it is forwarded to."""
    return {24100: 24100, gateway: gateway + 10000}


def mac_of(routes: str) -> str:
    """The Mac's address: where the default route goes, in a table of routes as Linux's `/proc/net/route` writes it."""
    for line in routes.splitlines():
        match line.split():
            case [_, "00000000", to, *_]:
                # Four bytes in hexadecimal, the last of the address first.
                return str(IPv4Address(bytes.fromhex(to)[::-1]))
            case _:
                pass
    raise ValueError("this container has no default route, so the Mac's address is unknown")


async def bridged(command: Sequence[str], ports: Mapping[int, int], host: str) -> int:
    """Run `command` with each port of localhost forwarded to its port of `host`, and give the command's exit status."""

    def answering(there: int) -> Callable[[asyncio.StreamReader, asyncio.StreamWriter], Awaitable[None]]:
        async def answer(near: asyncio.StreamReader, nearer: asyncio.StreamWriter) -> None:
            try:
                far, farther = await asyncio.open_connection(host, there)
            except OSError as why:
                print(f"localhost_bridge: {host}:{there} does not answer: {why}", file=sys.stderr)
                nearer.close()
                return
            try:
                async with asyncio.TaskGroup() as both_ways:
                    both_ways.create_task(_carried(near, farther))
                    both_ways.create_task(_carried(far, nearer))
            except* ConnectionError:
                pass  # One end broke it off. Closing tells the other.
            finally:
                farther.close()
                nearer.close()

        return answer

    servers = [await asyncio.start_server(answering(there), "127.0.0.1", here) for here, there in ports.items()]
    process = await asyncio.create_subprocess_exec(*command)
    # Whoever interrupts this means the command: a run of pytest then reports what it has.
    loop = asyncio.get_running_loop()
    loop.add_signal_handler(signal.SIGINT, process.send_signal, signal.SIGINT)
    try:
        return await process.wait()
    finally:
        loop.remove_signal_handler(signal.SIGINT)
        for server in servers:
            server.close()


async def _carried(source: asyncio.StreamReader, sink: asyncio.StreamWriter) -> None:
    """Carry what one end says to the other, and that it has no more to say. It may still be waiting for an answer."""
    while said := await source.read(65536):
        sink.write(said)
        await sink.drain()
    try:
        sink.write_eof()
    except OSError as why:
        # The other has gone already, so nobody is left to tell. This is no ConnectionError to Python.
        if why.errno != errno.ENOTCONN:
            raise


if __name__ == "__main__":
    try:
        sys.exit(asyncio.run(bridged(sys.argv[1:], forwarded(gateway().port), mac_of(Path("/proc/net/route").read_text()))))
    except pytest.exit.Exception as untold:
        sys.exit(untold.msg)
