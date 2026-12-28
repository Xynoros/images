# Writing tests

## Minimal spec

A document of its own, something done to it, and what the knowledge base
holds afterwards:

```python
# specs/test_NN_short_name.py
"""What it guards, and what is broken when it fails."""

from xynolog.types import LinkingJobParams

from suite.documents import PHOTOSYNTHESIS, upload_copy
from suite.jobs import done
from suite.sign_in import Client


async def test_what_is_so_in_words(client: Client, other_client: Client) -> None:
    resource_id = await upload_copy(client, PHOTOSYNTHESIS)

    done(await client.mark.delegate(resource_id, LinkingJobParams(motivation="linking", entity_types=["Concept"])))

    # Read by another session: this is what was stored.
    assert await other_client.browse.annotations(resource_id).fresh(), "the job stored references"
```

`make test-python` checks a spec's types, lints and format, and that it can be
imported, without a stack.

## What a spec is given

Two fixtures, from [`specs/conftest.py`](../specs/conftest.py). Each is made
only for a test that names it.

| Fixture | What it is |
|---|---|
| `client` | A `XynologClient` of the Python SDK, signed in for this test, and closed when it ends. |
| `other_client` | A second sign-in of the same person. What it reads comes from the knowledge base, never from what `client` holds; what `client` hears of its doing came over the wire. |

The [spans of a failed test](jaeger.md) are kept with no fixture named.

Four marks:

| Mark | What it says |
|---|---|
| `@pytest.mark.limit(seconds)` | How long the test may take, when a minute is not enough. A test over its limit fails. |
| `@pytest.mark.slow` | It takes many minutes, so it runs only when a `-m` names it. |
| `@pytest.mark.model` | It passes or fails on what the inference model returns. |
| `@pytest.mark.workers` | It needs two workers, and something done to them before it, so it runs only by name with `-m workers`. |

And [`suite/`](../suite), one file each:

- [`documents.py`](../suite/documents.py) — the documents, and `upload_copy`.
- [`anchored_text.py`](../suite/anchored_text.py) — what a worker read of a PDF,
  and the rectangles on its pages.
- [`waiting.py`](../suite/waiting.py) — `shows`, what a live query shows once it
  is as expected; `eventually`, for what no event tells of; `within`, for any
  other wait.
- [`jobs.py`](../suite/jobs.py) — `done`, what a completed job did. A job
  that could read nothing completes too, so its completion alone proves
  nothing.
- [`generated.py`](../suite/generated.py) — `assert_generated_at`, a
  generation's resource read back.
- [`large_document.py`](../suite/large_document.py) — a text too long for
  one inference call.
- [`sign_in.py`](../suite/sign_in.py) — `signed_in`, the sign-in itself, for a
  client that several tests share.

## A document of the test's own

Upload what the test works on; never look for something already there. An
annotation's id is worked out from what the annotation is, so a job run again
over a resource it has annotated already may record nothing new, and a count
of what a job added would be wrong on the second run.

The knowledge base is shared all the same, and so is what is not in a
resource: the vocabulary, the search index, the queue. Give what a test adds
there a name of the run's (`f"e2e-…-{time.time_ns()}"`), and assert on that
name, never on a count of everything.

A test makes the state it needs, so there is nothing to skip for. Never leave
a test passing because it silently returned early.

## Assert on what was stored

"The job completed" is a weak assertion. It passes for a worker that dropped
every entity it extracted, and for one that wrote its artifact somewhere else
than it was told.

"The annotations are on the resource when another session reads it" is a
strong one. Read back with `other_client`, by `.fresh()`, which asks the
knowledge base and never answers from a cache.

## Wait for things, not for time

- A command or an upload is answered once it is recorded, and a job completes
  once what it made is. A `.fresh()` read after either sees it: do not poll.
- `shows` waits for what an event brings to a live query, such as what another
  session did. Hold the query open (`async with query:`) from before that, as
  an app does while it shows it: one that is not held is only asked again.
- `eventually` asks again and again. It is for what no event tells of: the
  search index, which the Smelter fills.
- To prove that something did *not* arrive, send something later the same way
  and wait for that
  ([`test_17_tag_schema_single_delivery`](../specs/test_17_tag_schema_single_delivery.py)).
  A sleep proves nothing on a slow machine and wastes time on a fast one.
- Wait for several things at once with `asyncio.gather`. A wait that fails
  inside a `TaskGroup` comes out as an exception group, with its reason buried.

## What to target

The bar for adding an e2e test: **a path that has broken before and
which unit tests can't catch.** Cross-layer regressions — SSE timing, a job
whose result was never stored, what one session does reaching another — are
the sweet spot. Logic inside one component should stay in unit tests.
