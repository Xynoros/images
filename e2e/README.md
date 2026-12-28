# End-to-End Smoke Tests

pytest specs that drive a locally running stack through its gateway, by the
Python SDK, as an app does. Intended to catch cross-layer regressions (SSE
timing, bus round-trips, a job that reports success and stored nothing) that
unit and component tests can't.

The SDK is the one the images are built with. No app is opened, and no web
browser: the one page a spec asks for is the issuer's login page, to sign in.

## Stack smoke test

The image repository builds images only. The optional real-stack smoke script
uses the separately installed `xynolog` CLI (set `XYNOLOG` to its executable path
if needed) to start a knowledge base from the selected images. The specs' SDK
comes from where the images' does: the checkout `SDK_REPO` names (`../sdk`), or
the bundle `SDK_ARTIFACTS` names:

```sh
make build
make stack-up
make e2e
make e2e-workers E2E_MODEL=gemma4:26b   # what takes two workers
make stack-down
make smoke                 # self-cleaning combined flow
```

Set `SMOKE_TAG` to use another image tag. `E2E_MODEL` chooses the test KB's
model, and `E2E_ARGS` holds arguments of pytest's; for example:

```sh
make e2e E2E_MODEL=gemma4:26b E2E_ARGS='-m slow specs/test_21_large_document.py --count=5'
```

`make e2e` and `make e2e-workers` expect a stack started with `make stack-up`,
which starts none while one of your own runs: stop that first. On failure they
leave the test KB running for inspection
([how to read it](../tests/stack/README.md)); `make stack-down` cleans up the
stack and any failed test KBs. `make smoke` always attempts teardown.

A published image tag can replace `local`. `e2e` creates a separate test KB and
user, runs the specs in their container, and waits for its job queue to drain.
Successful runs clean up automatically; failed runs remain for inspection until
`down`. Use `--model` to choose the test KB's model, and arguments after `--`
for pytest.

## Quick start

Prereqs: the dev stack is up, with its ports published on the host. Full
rebuild/start flow in [docs/containers.md](docs/containers.md).

From the root of this repository:

```sh
# An SDK checkout, at the commit the stack's images were built with.
export SDK_REPO=../sdk

export E2E_GATEWAY_URL=http://localhost:4000
export E2E_EMAIL=admin@example.com
export E2E_PASSWORD=password

e2e/run.sh
```

[`run.sh`](run.sh) runs the specs in a container that has all they need, so
nothing is installed on the host. Its arguments are pytest's
([docs/running.md](docs/running.md)).

The specs write to the knowledge base, and what they write stays in it.

> **`localhost`, and never a container's own IP** (from `container ls`). That
> fails twice over:
>
> - **Container IPs change on every stack restart.** An address read even
>   minutes earlier fails every test at its sign-in.
> - **It splits services across hosts.** `test_19_worker_vitals` asks for the
>   health of the worker `local` at `<gateway-host>:24100`, because the
>   published ports are co-located on the host. Point the suite at the *gateway
>   container's* IP and that becomes the gateway's own `:24100`, which nothing
>   is listening on.

> If every test fails at its sign-in with a network error, the specs'
> container can't reach the host-published gateway — see
> [Container networking](#container-networking-reaching-the-host).

## The SDK and the lock

[`uv.lock`](uv.lock) locks every package of the suite's but the SDK: each
commit of the SDK is another wheel, and the one wanted is the one the images
are built with. [`sync.sh`](sync.sh) makes the suite's environment of the two,
and fails when the SDK requires a package, or a version, that the lock doesn't
have. Then name what the SDK requires in [`pyproject.toml`](pyproject.toml),
and write the lock again, from the root of this repository:

```sh
scripts/python-container.sh --volume "$PWD/e2e:/e2e" --workdir /e2e -- uv lock --upgrade
```

## Container networking: reaching the host

The specs run in a **container**, but the stack is published on the **host**.
Inside the container `localhost` is the container itself, and a container's own
IP changes on every restart.

Under Apple `container` the stack publishes what a person opens on the Mac's
loopback, which no container reaches, and what the containers dial on the
**host bridge address**, `192.168.64.1`, which every container reaches and
which is stable across restarts. The gateway, which a person and a container
both open, takes a second port there, 10000 above its own: `:14000`.

[`suite/localhost_bridge.py`](suite/localhost_bridge.py) joins the two. In the
container it runs pytest, and for as long as that runs it listens on the
container's `localhost` and forwards each port to where a container reaches it:
the gateway's (`:4000`→`:14000`), which it takes from `E2E_GATEWAY_URL`, and
`:24100`, the worker `local`'s health, as it is. So the suite asks for both at
`http://localhost:*`. It signs in at the issuer the gateway names,
`http://192.168.64.1:8080`, which a container reaches without the bridge. The
launcher's tests hold the bridge's ports to the launcher's own.

Under Docker and Podman the container is on the host's network, where
`localhost` is the host, and there is no bridge. The issuer the gateway names
is `http://keycloak.localhost:8080` there, and in the container every name that
ends in `.localhost` is the container's own machine.

## Docs

- [Running the specs](docs/running.md) — invocation, one spec, repeating a
  test, an environment on the host.
- [Containers and rebuild flow](docs/containers.md) — Apple container
  CLI, rebuilding images after code changes, IP refresh.
- [Writing tests](docs/writing.md) — spec template, the fixtures, a
  document of the test's own, waiting without sleeping.
- [Debugging failures](docs/debugging.md) — the report, the wire log,
  diagnostic specs, gateway-log tailing, instrument don't speculate.
- [Bus logging](docs/bus-logging.md) — the wire logger, in the suite's
  clients and in every service.
- [Jaeger evidence](docs/jaeger.md) — the distributed traces of a failed
  test's time window, written beside the run's report.
- [Live monitoring](docs/live-monitoring.md) — sibling workflow for
  bug-hunting on the running stack, with no spec. Streaming
  per-container error tails + on-demand snapshot of the last N
  seconds across logs and Jaeger spans. How "live monitoring caught
  X" turns into "e2e spec Y".
- [Known gotchas](docs/gotchas.md) — sharp edges.

## The specs

[`specs/`](specs) holds one `test_NN_short_name.py` per path it guards; a
regression in that path fails that spec. What they share is in
[`suite/`](suite), and the documents they upload are in
[`documents/`](documents). [`tests/`](tests) holds the tests of `suite/` and of
how a run behaves, which need no stack.

Tests marked `slow` take many minutes, and run only when a `-m` names them.

Tests marked `workers` need two workers there, and one of them switched off or
killed in between, which no test can do. So each is run by itself, by name, with
`-m workers`. [`test_32_two_workers.py`](specs/test_32_two_workers.py) says what
comes before each, and `make e2e-workers` does all of it.

Tests marked `model` pass or fail on what the inference model returns: a
delegated job's annotations, a generation, a structured reply. A model too small
to answer in valid JSON, or too slow on the machine, fails them while every
other test passes. `e2e/run.sh` runs them with the rest, and
`e2e/run.sh -m model` runs them alone. `make e2e` leaves them out unless
`E2E_ARGS` has a `-m` of its own: on a four-core runner with no GPU, neither
`gemma3:270m` nor `gemma3:1b` answered such tests correctly within their
timeouts.

## Scope

- **Not a gate on pull requests.** Run it against a stack you brought up.
- **Own documents.** A test uploads its own copy of what it works on
  ([`suite/documents.py`](suite/documents.py)), so nothing an earlier
  test or run left changes what it finds. It leaves its copy behind.
- **Real sign-in.** Each test signs in as an app does, at the launcher-run
  Keycloak: it fills in the login page and sends it
  ([`suite/login_page.py`](suite/login_page.py)). An account's first sign-in
  asks for a name, which `xynolog useradd` does not set, and the suite gives
  one.
- **One at a time, no retries.** Specs share the knowledge base; a flake is
  diagnosed, not retried away.

## CI

Continuous integration checks what needs no stack, as `make test-python` does:
the suite's types, lints and format, and its [`tests/`](tests). The real-stack
e2e smoke requires a running container engine, Ollama or another configured
inference provider, and an installed `xynolog` CLI, so it is run explicitly with
`tests/stack/smoke-stack.sh`.

## Running against freshly-built images

Build the image set from this checkout, then use a KB configured for the local
tags with `xynolog`:

```sh
make build
# In a knowledge base directory, update configured image references to :local,
# then run the stack with xynolog using that configuration.
xynolog start
```

The standalone `tests/stack/smoke-stack.sh` automates this flow for a fresh KB.
The specs can also run directly against a stack already running on
the host; see the [Quick start](#quick-start).

## Gotchas

- **Apple Container `--rm` is unreliable.** Stopped xynolog-* containers
  often linger and conflict on next start with `Error: container with
  id xynolog-foo already exists`. Wipe with `container stop $name &&
  container rm $name` before retrying.
- **Host Ollama needs `OLLAMA_HOST=0.0.0.0`.** Otherwise the gateway
  container can't reach it. Either configure Ollama Desktop with
  `launchctl setenv OLLAMA_HOST 0.0.0.0` (and quit/relaunch), or use
  `xynolog start --config anthropic` to skip Ollama entirely.
- **Code changes require rebuilding the `:local` images.** Rerun `make build`:
  `make stack-up` starts the images there are, and builds none. On a stack you
  started yourself, then restart it with `xynolog start`, its documents naming
  the `:local` images. Without the
  rebuild + restart, you'll run yesterday's images with today's source.
- **The suite's own spans are not exported.** Gateway / worker / smelter
  produce traces; the suite's client does not. End-to-end traces
  therefore start at `bus.dispatch:*` (server-side EMIT receive)
  rather than the client's `bus.emit:*`.
