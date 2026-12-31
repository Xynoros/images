# Debugging failures

## Fastest inner loop

In order:

1. **Run just that test with the bus log**: `XYNOLOG_BUS_LOG=1`, and
   `-k <its name> --count=3`. Three runs tells you flaky vs.
   deterministic. See [running.md](running.md) and
   [bus-logging.md](bus-logging.md).
2. **Tail gateway logs during the run**: `container logs --follow xynolog-<kb>-gateway`
   (`<kb>` is the knowledge base's did:web domain made safe for a name:
   [the launcher's names](https://github.com/xynoros/docs/blob/main/operator/services/OVERVIEW.md#the-launchers-names)).
   If the event never reaches the gateway, it's a client-side
   emit/subscribe problem; if the gateway logs the emit but no
   response comes back through SSE, it's a result-channel or SSE
   wiring problem.
3. **Read the [report](#the-report).**
4. **Read what the services did meanwhile**: the spans beside the
   report, and each container's log cut to the test's time window. Both are
   described in [jaeger.md](jaeger.md).
5. **Write a throwaway diagnostic spec** — see
   [below](#diagnostic-specs).

**Instrument, don't speculate.** Add a logger call to
the product code, rebuild + restart the relevant container, re-run the
test. That's usually faster than 20 minutes
of reasoning about what *should* happen.

## The report

The terminal has it, and `e2e/test-results/report.xml` has it as JUnit writes
one. Of each failed test it says:

- The line that failed, and all of what it compared.
- What the test wrote, under `Captured stderr`: the wire log, when it was on.
- How long the test took. A test over its limit says so.

A test that fails in setting up `client` or `other_client` did not sign in.
When the issuer refused, the error is a `LoginPageError`, with what the
issuer's page said.

The last lines name the directory of each failed test under
`e2e/test-results/`, where its [Jaeger evidence](jaeger.md#what-is-written) is.
The next run empties all of it.

## <a name="diagnostic-specs"></a>Diagnostic specs

When a real test fails and you suspect the **test's own setup** is
wrong — not the product — write a diagnostic spec with the minimum
flow and no assertions:

```python
# specs/test_99_diagnostic.py: delete it when done.
import pytest
from xynolog.types import LinkingJobParams

from suite.documents import PHOTOSYNTHESIS, upload_copy
from suite.sign_in import Client


@pytest.mark.limit(120)
async def test_diagnostic(client: Client) -> None:
    resource_id = await upload_copy(client, PHOTOSYNTHESIS)
    async for event in client.mark.delegate(resource_id, LinkingJobParams(motivation="linking", entity_types=["Concept"])):
        print(event)
```

Run it with `-s`, so that what it prints is in the terminal as it comes, and
with `XYNOLOG_BUS_LOG=1`, so that every frame its client hears is too.

If the diagnostic succeeds where the real test fails, the delta
between them *is* the bug — usually a too-tight assertion, or a read of
something that is only true a little later
([writing.md](writing.md#wait-for-things-not-for-time)).

Delete the diagnostic as soon as you know.

## Tailing gateway logs during a test

```sh
container logs --follow xynolog-<kb>-gateway
```

Useful columns in the JSONL log lines:

- `"component":"bus"` — every emit goes through `/bus/emit` and logs
  a line. Absent ⇒ the client didn't reach the gateway.
- `"correlationId"` — match with the `cid=...` in the client's bus
  log to trace one request end-to-end.
- `"message":"Incoming request"` / `"Outgoing response"` — HTTP-level
  entries.
