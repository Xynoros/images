"""Waiting for things, and not for time.

Each wait has a limit, and one that runs out fails the test with what was
there instead of what was waited for.
"""

import asyncio
from collections.abc import AsyncGenerator, Awaitable, Callable
from contextlib import asynccontextmanager

import pytest
from xynolog.cached import Cached
from xynolog.types import CacheState, CacheStateFailed, CacheStatePending, CacheStateReady

__all__ = ["eventually", "shows", "within"]


@asynccontextmanager
async def within(seconds: float, otherwise: Callable[[], str]) -> AsyncGenerator[None]:
    """Fails the test, saying `otherwise`, when what is inside is not over after `seconds`.

    A `TimeoutError` of another limit, met inside, is raised as it is.
    """
    limit = asyncio.timeout(seconds)
    try:
        async with limit:
            yield
    except TimeoutError:
        if limit.expired():
            pytest.fail(otherwise())
        raise


async def shows[T](query: Cached[T], expected: Callable[[T], bool], what: str, *, seconds: float = 15) -> T:
    """What a live query shows once it is `expected`: now, or once an event has changed it.

    Nothing is asked again meanwhile. To see that a change reached the client
    by itself, hold the query open (`async with query:`) from before what
    changes it, as an app holds it while it shows it. One that is not held is
    asked when this begins, and may be answered with the change already made.

    A query that fails, fails the test at once, with why.
    """
    state: CacheState[T] = CacheStatePending(status="pending")
    async with within(seconds, lambda: f"after {seconds} s the query does not show {what}: {state}"), query as states:
        async for state in states:
            match state:
                case CacheStateReady(value=value) if expected(value):
                    return value
                case CacheStateFailed(error=error):
                    raise error
                case _:
                    pass
    pytest.fail(f"the client closed before the query showed {what}: {state}")


async def eventually[T](read: Callable[[], Awaitable[T]], expected: Callable[[T], bool], what: str, *, seconds: float) -> T:
    """What `read` gives once it is `expected`, asked again and again until it is: for what no event tells of.

    A read that fails, fails the test at once, with why.
    """
    answers: list[T] = []
    async with within(seconds, lambda: f"after {seconds} s it is not so that {what}: {answers[-1:]}"):
        while True:
            answers.append(await read())
            if expected(answers[-1]):
                break
            await asyncio.sleep(0.25)
    return answers[-1]
