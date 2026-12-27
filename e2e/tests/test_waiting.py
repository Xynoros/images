"""The waits: what each gives, and how each fails."""

import asyncio
from collections.abc import Iterator, Mapping

import pytest
from pydantic import JsonValue
from xynolog.channels import BRIDGED_CHANNELS
from xynolog.client import XynologClient
from xynolog.errors import BusRequestError
from xynolog.testing import FaultyTransport, create_test_client
from xynolog.timing import ClientTiming

from suite.waiting import eventually, shows, within


def knowing_types(*answers: list[str]) -> XynologClient[FaultyTransport]:
    """A client of a knowledge base that is asked for nothing but its entity types, and answers each time with the next of these."""
    told: Iterator[list[str]] = iter(answers)

    def answer(operation: str, _asked: Mapping[str, JsonValue]) -> JsonValue:
        assert operation == "browse:entity-types-requested"
        return {"entityTypes": [*next(told)]}

    return create_test_client(timing=ClientTiming(), transport=FaultyTransport(channels=BRIDGED_CHANNELS, make_response=answer)).client


async def test_a_limit_that_runs_out_fails_the_test_with_what_it_was_told_to_say() -> None:
    with pytest.raises(pytest.fail.Exception, match="it took too long"):
        async with within(0.01, lambda: "it took too long"):
            await asyncio.sleep(10)


async def test_the_timeout_of_another_limit_is_raised_as_it_is() -> None:
    with pytest.raises(TimeoutError):
        async with within(10, lambda: "it took too long"), asyncio.timeout(0.01):
            await asyncio.sleep(10)


async def test_a_query_that_shows_what_is_expected_gives_it() -> None:
    async with knowing_types(["Person"]) as client:
        assert await shows(client.browse.entity_types(), lambda types: "Person" in types, "the type") == ["Person"]


async def test_a_query_is_waited_for_until_a_change_reaches_it() -> None:
    async with knowing_types(["Person"], ["Person", "Place"]) as client:
        types = client.browse.entity_types()
        async with types:
            assert await shows(types, bool, "any type") == ["Person"]
            waiting = asyncio.create_task(shows(types, lambda now: "Place" in now, "the new type"))
            await asyncio.sleep(0)
            assert not waiting.done()
            types.invalidate()
            assert await waiting == ["Person", "Place"]


async def test_a_query_that_never_shows_it_fails_the_test_with_what_it_shows() -> None:
    async with knowing_types(["Person"]) as client:
        with pytest.raises(pytest.fail.Exception, match=r"after 0\.05 s the query does not show the new type: .*'Person'"):
            await shows(client.browse.entity_types(), lambda types: "Place" in types, "the new type", seconds=0.05)


async def test_a_query_that_fails_fails_the_test_at_once_with_why() -> None:
    made = create_test_client(timing=ClientTiming())
    made.transport.refuse_when(lambda operation, _asked: {"code": "rejected", "message": f"no {operation} today"})
    async with made.client as client:
        with pytest.raises(BusRequestError, match="no browse:entity-types-requested today"):
            await shows(client.browse.entity_types(), bool, "any type")


async def test_a_wait_does_not_outlive_the_client() -> None:
    async with knowing_types(["Person"]) as client:
        waiting = asyncio.create_task(shows(client.browse.entity_types(), lambda types: "Place" in types, "the new type"))
        await asyncio.sleep(0.01)
    with pytest.raises(pytest.fail.Exception, match="the client closed before the query showed the new type"):
        await waiting


async def test_what_no_event_tells_of_is_asked_again_until_it_is_so() -> None:
    answers = iter([1, 2, 3])

    async def read() -> int:
        return next(answers)

    assert await eventually(read, lambda n: n == 2, "it is two", seconds=5) == 2
    assert next(answers) == 3, "and no more once it is"


async def test_what_never_comes_to_be_so_fails_the_test_with_the_last_answer() -> None:
    async def read() -> int:
        return 41

    with pytest.raises(pytest.fail.Exception, match=r"after 0\.05 s it is not so that it is 42: \[41\]"):
        await eventually(read, lambda n: n == 42, "it is 42", seconds=0.05)


async def test_a_read_that_fails_fails_the_test_at_once() -> None:
    async def read() -> int:
        raise ConnectionRefusedError("nobody there")

    with pytest.raises(ConnectionRefusedError, match="nobody there"):
        await eventually(read, bool, "anything", seconds=60)
