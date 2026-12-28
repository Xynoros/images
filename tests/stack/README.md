# Real-stack smoke test

The stack smoke exercises built images through the separately installed `xynolog`
launcher. Set `XYNOLOG` to its executable path if it is not on `PATH`.

From the repository root:

```sh
make build
./tests/stack/smoke-stack.sh up local
./tests/stack/smoke-stack.sh e2e
./tests/stack/smoke-stack.sh e2e --model gemma4:26b -- -m slow specs/test_21_large_document.py
./tests/stack/smoke-stack.sh down
./tests/stack/smoke-stack.sh run local --e2e
```

`e2e` runs the specs with the Python SDK, from where `make build` takes the
images' crates: the checkout `SDK_REPO` names, or the bundle `SDK_ARTIFACTS`
names. Set one of them. `make e2e` and `make smoke` set `SDK_REPO` to `../sdk`.

A published image tag can replace `local`. `up` starts a fresh knowledge base,
checks service health and identity, and leaves it running. `e2e`
creates a separate knowledge base and user, then runs the
[end-to-end specs](../../e2e/README.md) against it: less those marked `slow` and
those marked `model`, unless the arguments after `--` have a `-m` of their own.
It checks the job queue and removes a successful run; a failed run stays available
for diagnosis until `down` removes it. `down` stops the stack, restores the
Worker's document and takes the stack's knowledge base off the Worker's list,
both of which the launcher keeps for the whole machine.

`make test-python` checks the smoke script against stand-ins without starting
containers, with the repository's other Python (`scripts/test-python.sh .` runs
only that).
