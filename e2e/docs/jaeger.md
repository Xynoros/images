# Jaeger evidence

Companion to [`bus-logging.md`](bus-logging.md). Where that log is a
grep-friendly line for each event that crosses the wire (Tier 1), this is the
**distributed spans** the stack recorded meanwhile, across gateway / worker /
smelter (Tier 2): the suite takes them from Jaeger when a test ends, and
writes them beside its report.

A failed test's directory ends up with the cross-process trace tree — so the
developer can see which service failed, and in what, without manually fetching
from the Jaeger UI.

## How it wires

[`specs/conftest.py`](../specs/conftest.py) sees to it for every spec: a spec
names nothing and changes nothing. When a test is over, and its fixtures with
it, [`suite/evidence.py`](../suite/evidence.py):

1. Queries Jaeger's `/api/traces` for each configured service over
   the test's time window (with 5s slack on both sides). The window begins
   with the test's sign-in.
2. Writes the traces, a summary, and convenience trace links to
   `e2e/test-results/<spec>.<test>/`. The run's last lines name each such
   directory.

A trace doesn't say which test it is of. The suite runs one test at a time, so
a window holds that test's traces, and those of whatever else used the stack
meanwhile.

## Configuration

Three env vars, all optional:

| Variable | Default | Purpose |
|---|---|---|
| `JAEGER_QUERY_URL` | `http://localhost:16686` | Jaeger UI/Query base URL. |
| `JAEGER_SERVICES` | `xynolog-gateway,xynolog-worker-*,xynolog-smelter` | Comma-separated services to query. One that ends in `*` is every service Jaeger holds whose name begins so: each worker is a service of its own. |
| `JAEGER_ATTACH` | `failure` | When to keep evidence — `failure` (default), `always`, or `off`. |

The default `failure` mode means passing tests don't pay the per-test
Jaeger query latency. `always` is useful when designing new tests and
you want to see what spans fire on the happy path; `off` asks Jaeger for
nothing and writes nothing (e.g. on a developer's laptop without the
observability container running).

**Under Apple `container` the suite's container reaches no Jaeger.** The
launcher publishes Jaeger's page on the Mac's loopback alone, so the summary
says that no service was answered for, and no traces are written. `make e2e`
leaves the stack up when a test fails: read them at `http://localhost:16686`,
for the time window the summary states.

## What is written

For a failed test (or for each with `JAEGER_ATTACH=always`):

| File | Contents |
|---|---|
| `jaeger-summary.json` | Test name, status, time window, services queried, those Jaeger did not answer for and why, and how many traces were found. |
| `jaeger-window-traces.json` | Array of `{ service, traces }` for every trace in the test's time window across all configured services, with the full span JSON. |
| `jaeger-trace-links.txt` | Newline-separated `${JAEGER_QUERY_URL}/trace/<id>` URLs. Click to open in the Jaeger UI. |

Where there are no traces there is the summary alone.

## Companion: container log slices

Apple Container's CLI is host-only and not reachable from inside the
specs' container, so per-test container logs can't be captured by
the run. [`scripts/slice-container-logs.py`](../scripts/slice-container-logs.py)
fills that gap as a host-side post-process: after a run, it
walks `test-results/`, reads each test's `jaeger-summary.json` for the
`startedAtIso` / `endedAtIso` window, dumps logs from each container,
and writes a `<container>.log` slice into the test's output directory.

```sh
# After e2e/run.sh
python3 e2e/scripts/slice-container-logs.py
```

That writes `xynolog-<kb>-gateway.log`, `xynolog-worker-<name>.log`, and
`xynolog-<kb>-smelter.log` (when each has events in the test window) into
every test directory next to the existing Jaeger artifacts. Combined
with the `jaeger-*.json` artifacts, a
failing test's directory ends up with the full cross-process record.

Defaults:

- **Containers**: `gateway,worker,smelter`. A bare product is the one
  container named `xynolog-<product>` (a shared one, such as
  Ollama) or `xynolog-<kb>-<product>` (a knowledge base's, where `<kb>`
  is its did:web domain made safe for a name:
  [the launcher's names](https://github.com/xynoros/docs/blob/main/operator/services/OVERVIEW.md#the-launchers-names)).
  With several knowledge bases running, a bare product matches several
  and is skipped. `worker` is every worker, `xynolog-worker-<name>`. Override
  with `--containers <comma-list>` of products or full names.
- **Filtering**: lines whose JSON `timestamp` is in the test window.
  Lines without a parseable timestamp (boot banners, panic dumps) are
  dropped — pass `--keep-full` to also write the verbatim
  `<container>.full.log` per test.
- **Volume**: dumps the full container log per container once, then
  slices in memory per test. For long-running containers with high
  log volume use `--max-lines N` to cap the dump from the tail.

The script reads `startedAtIso` / `endedAtIso` from each test's
`jaeger-summary.json` (written by [`suite/evidence.py`](../suite/evidence.py)),
so it's safe to run multiple times — only the slices change,
the underlying container logs are immutable for the duration of the
container's runtime.

## Limitations

- **The suite's own client exports no spans.** A trace starts where the
  gateway receives the request.
- **The log slicer runs on the host, not inside the test process.**
  The slices are there once it has run, and the next run of the specs takes
  them away with everything else in `test-results/`.

## Implementation

- [`suite/evidence.py`](../suite/evidence.py) — the queries and the
  files.
- [`specs/conftest.py`](../specs/conftest.py) — has them made for every
  spec.
- [`scripts/slice-container-logs.py`](../scripts/slice-container-logs.py)
  — the host-side post-process that slices container logs to test
  windows.
