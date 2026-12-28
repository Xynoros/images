# Running the specs

[`run.sh`](../run.sh) runs them in a container, against a stack that is up.
Bringing the stack up is covered in [containers.md](containers.md). This doc
covers invocation only.

## Requirements

- A running gateway with a known user account.
- The Python SDK the stack's images were built with: `SDK_REPO` names an SDK
  checkout at that commit, or `SDK_ARTIFACTS` an SDK artifact bundle.

## Environment variables

Three are required. They have no defaults, on purpose: no run signs in as
someone, or writes to a knowledge base, that nobody named.

| Var | Purpose |
|---|---|
| `E2E_GATEWAY_URL` | The gateway of the knowledge base under test, such as `http://localhost:4000`. |
| `E2E_EMAIL` | User to sign in as. |
| `E2E_PASSWORD` | Password for that user. |

`XYNOLOG_BUS_LOG` turns on [the wire log](bus-logging.md), and three more
configure [the Jaeger evidence](jaeger.md#configuration).

The user must exist in the stack's issuer. The stack flow in
[containers.md](containers.md#restarting-the-stack-on-new-images) creates
`admin@example.com` / `password` with `xynolog useradd`.

## Invocation

The arguments are pytest's, and a path is one below `e2e/`:

```sh
# Every spec but the slow ones and those for two workers
e2e/run.sh

# One spec
e2e/run.sh specs/test_02_open_resource.py

# The tests with these words in their names
e2e/run.sh -k finds_it

# The slow ones of one spec, which run only when a -m names them
e2e/run.sh -m slow specs/test_21_large_document.py

# Up to the first failure
e2e/run.sh -x

# Those that failed in the last run
e2e/run.sh --last-failed

# What there is, and nothing run
e2e/run.sh --collect-only --quiet
```

`make e2e` runs the same script against a knowledge base it makes, and gives it
what `E2E_ARGS` holds.

**Repeat to catch flakes:** add `--count=5`. A deterministic
test passes 5/5; one that races SSE fails a
fraction of the time. Use this any time a test "works on my machine"
but fails elsewhere, or before claiming a flake is fixed.

```sh
e2e/run.sh specs/test_02_open_resource.py --count=5
```

A run writes its report to `e2e/test-results/`, in place of the last run's: see
[debugging.md](debugging.md#the-report).

## How it reaches the stack

At `localhost`, under each container runtime: under Docker and Podman the
container is on the host's network, and under Apple `container` a
[bridge](../README.md#container-networking-reaching-the-host) forwards the
container's `localhost` to the host. A container's own IP won't do, for the
reasons the [quick start](../README.md#quick-start) gives.

## An environment on the host

For an editor, or for `--pdb`, with [uv](https://docs.astral.sh/uv/) installed:

```sh
e2e/sync.sh "$(bash build-tools/prepare-sdk-artifacts.sh python)"
cd e2e
.venv/bin/pytest specs --pdb
```

A plain `uv sync` or `uv run` there takes the SDK out again: `uv.lock` doesn't
have it.

On a Mac under Apple `container` everything a spec asks for is at the host's
own `localhost` but the worker's health, so `test_19_worker_vitals` fails there.
