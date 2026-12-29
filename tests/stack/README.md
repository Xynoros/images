# Real-stack smoke test

The stack smoke exercises built images through the separately installed `xynolog`
launcher. Set `XYNOLOG` to its executable path if it is not on `PATH`. Only `up`
needs to be told: the other commands run the launcher `up` ran.

**Stop a stack of your own first** (`xynolog stop`). The containers of this one
have the same names and would take their place, so `up` starts nothing while
something holds a port it needs, and says which.

From the repository root:

```sh
make build
./tests/stack/smoke-stack.sh up local
./tests/stack/smoke-stack.sh e2e
./tests/stack/smoke-stack.sh e2e --model gemma4:26b -- -m slow specs/test_21_large_document.py
./tests/stack/smoke-stack.sh workers --model gemma4:26b
./tests/stack/smoke-stack.sh down
./tests/stack/smoke-stack.sh run local --e2e
```

`e2e` runs the specs with the Python SDK, from where `make build` takes the
images' crates: the checkout `SDK_REPO` names, or the bundle `SDK_ARTIFACTS`
names. Set one of them. `make e2e` and `make smoke` set `SDK_REPO` to `../sdk`.

A published image tag can replace `local`. `up` starts a fresh knowledge base,
checks service health and identity, and leaves it running. `e2e`
creates a separate knowledge base and user, then runs the
[end-to-end specs](../../e2e/README.md) against it: less those marked `slow`,
`model` or `workers`, unless the arguments after `--` have a `-m` of their own.
It checks the job queue and removes a successful run; a failed run stays available
for diagnosis until `down` removes it.

`workers` makes a knowledge base and a user in the same way, and tries there what
takes two workers: each does the job asked of it by name, and a job whose worker
is killed is given back and done by the other. The first step that fails ends the
run. The model has to be one that passes the specs marked `model`.

`down` stops the stack and checks that every port is free again. Then it removes
what the runs made. While a port is still held it removes nothing, so that you
can run it again.

The launcher runs in a home of its own here,
`~/.cache/xynolog/stack-smoke/launcher`, so your own settings, keys and knowledge
bases are neither read nor changed. Your launcher knows nothing of this stack
either: read a failed run with `bin/xynolog` in that directory.

An Ollama that answers on this machine serves the models. Where none does, the
launcher runs one, which doesn't see your `~/.ollama` from that home: it keeps its
models in the volume `xynolog-ollama-models`, and downloads those it lacks.

`make test-python` checks the smoke script against stand-ins without starting
containers, with the repository's other Python (`scripts/test-python.sh .` runs
only that).
