"""How this directory's tests run: each in one task of asyncio's, with its fixtures, and within its limit."""

from collections.abc import Awaitable, Callable
from functools import wraps
from inspect import iscoroutinefunction

import pytest

from suite.waiting import within

MINUTE = 60


@pytest.fixture(scope="session")
def anyio_backend() -> str:
    """The SDK is asyncio's."""
    return "asyncio"


def _limited[**P](test: Callable[P, Awaitable[None]], seconds: float) -> Callable[P, Awaitable[None]]:
    @wraps(test)
    async def limited(*args: P.args, **kwargs: P.kwargs) -> None:
        async with within(seconds, lambda: f"the test is not over after {seconds} s"):
            await test(*args, **kwargs)

    return limited


@pytest.hookimpl(trylast=True)
def pytest_collection_modifyitems(items: list[pytest.Item]) -> None:
    """Hold each asynchronous test to its limit: a minute, or what its `limit` mark says."""
    for item in items:
        if isinstance(item, pytest.Function) and iscoroutinefunction(item.obj):
            mark = item.get_closest_marker("limit")
            item.obj = _limited(item.obj, MINUTE if mark is None else mark.args[0])
