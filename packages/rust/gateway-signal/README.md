# xynolog-gateway-signal

The gateway's signal plane, as a contract with no broker in it, and the plane
of a gateway on its own.

**Not published.** It is a crate of this workspace, built into the
[gateway](../../../gateway/README.md). A plane carries each frame to every
subscription to its channel and scope, and keeps the tables that every replica
of the gateway shares. The plane that replicas share is
[`xynolog-gateway-nats`](../gateway-nats/README.md)'s.
`scripts/check-dependency-boundaries.sh` holds that this crate links no NATS
client.

| Module | What it holds |
|---|---|
| the crate itself | `SignalPlane` and `SharedTable`, what each promises, and what is given to them and got from them: a frame, a subscription, a receipt |
| `in_process` | `InProcessPlane`: the fabric is the process, and the count of who received a frame is exact |

What the two traits promise together, and what another broker would take, is in
the gateway's
[ARCHITECTURE.md](../../../gateway/docs/ARCHITECTURE.md#the-signal-plane).

It has no tests of its own: the tests of
[`xynolog-gateway-routes`](../gateway-routes/README.md) run over `InProcessPlane`,
and the
[gateway's conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/gateway/README.md)
runs its cases on both planes.
