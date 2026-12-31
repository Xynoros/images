# Known gotchas

Sharp edges, and what to do about each.

## Container IPs change on every restart

Apple's container runtime assigns a fresh bridge IP on every
`container run` and every `container start` — not just on rebuild.
Never point the suite at one: point it at `http://localhost:4000`, with the
[bridge](../README.md#container-networking-reaching-the-host) in front of it.
See [containers.md § IP refresh](containers.md#ip-refresh).

## Naming the `:local` images is load-bearing

`make build` builds every Xynolog image as a local-only `:local`
tag — but the KB stack runs them only when its documents name them:
`ghcr.io/xynoros/xynolog-<service>:local` for each `image` in the
knowledge base's stack documents, and the worker's in its own document, the file
`xynolog settings worker --path` prints. An image still named `:latest` is
pulled as **published**, and your local code changes are invisible.
Forgetting this leads to "why isn't my gateway code change visible?"
confusion. See [containers.md § Restarting the stack on new images](containers.md#restarting-the-stack-on-new-images).

## A stack on older images than the suite's SDK

The suite asks with the SDK it was given, and the stack runs the images it was
started with. Where those are older, a test fails with `Unknown channel: …`, or
because the SDK refuses an answer by its shape. That is a verdict on the stack,
and not on what the test is about. Start the stack on images built with the
same SDK, and run the test again. See
[containers.md § Restarting the stack on new images](containers.md#restarting-the-stack-on-new-images).
