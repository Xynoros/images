# xynolog-gateway-routes

What the gateway answers: its routes, and what they share.

**Not published.** It is a crate of this workspace, built into the
[gateway](../../../gateway/README.md), whose binary reads the configuration,
makes the `App` these routes are served with, and listens. The signal plane is
handed to it, behind [`xynolog-gateway-signal`](../gateway-signal/README.md)'s
traits. `scripts/check-dependency-boundaries.sh` holds that this crate links no
NATS client.

| Module | What it holds |
|---|---|
| `app` | `App`: what every route is served with |
| `routes` | The route table, which is exactly the spec's operations, and a file for each group of handlers: `meta`, `tokens`, `content`, `bus`, `stream` |
| `http` | What every request goes through: its credential, its body held to its schema, the headers and the log line of its answer, and how an error reads |
| `principal` | Whom a token names |
| `tokens` | The key ring, and the media tokens it signs |
| `composition` | The ledger, the tables and the one standing subscription, opened over a plane |
| `ledger` | Who asked each request, so who may see its reply, and the replies kept for a client that connects again |
| `emit_keys` | What came of each emit sent with an `Idempotency-Key` |
| `limits` | The limits the spec states |
| `rates`, `stream_counts`, `refusals` | How often a principal may emit, how many streams it may hold, and how many refused credentials are counted against one holder before it has to wait |
| `archivist` | The Archivist's operations the gateway calls, as itself |
| `metrics` | The gateway's instruments |

How they work together is in the gateway's
[ARCHITECTURE.md](../../../gateway/docs/ARCHITECTURE.md) and
[AUTHENTICATION.md](../../../gateway/docs/AUTHENTICATION.md).

## Tests

They run over the plane in the process, with an issuer and an Archivist that
take no connection, or that the test plays. Who may emit each channel is read
from Protocol's registry. The gateway's behaviour, over HTTP and on both
planes, is held by its
[conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/gateway/README.md).
