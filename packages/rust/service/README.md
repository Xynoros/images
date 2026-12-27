# xynolog-service

What the Rust services of a knowledge base do alike. Each is a program that
runs and ends in one way. Beside the Archivist, a service also follows the
record, works in lanes, reads the catalog, confirms which knowledge base it
serves, connects to what it cannot start without, reads the Archivist's own
surface, answers for its health, and stops when it is told to.

The order a service starts in is its own, and is in its `main.rs`.

**Not published.** It is a crate of this workspace, built into every Rust
service of a knowledge base. To use Xynolog from Rust, the crate you want is [`xynolog`](https://github.com/xynolog/sdk/tree/main/rust/sdk).

| Module | What it is |
|---|---|
| `program` | What a service's `main.rs` is written with. `exit_with`: the process, which ends with the status the service answers, or with its refusal to start on stderr and status 1. `run`: the service on its runtime, one thread for each CPU it may use and no variable read for it, with its telemetry under way before it and sent after it. `http_client`: the one client it reaches everything over HTTP with. |
| `follower` | `Follower`: a projection kept by following the record by position, a cursor for each log it follows (`Cursors`), each log's events taken in turn, the record swept again after a drop, and a sweep repeated while the record goes unread. The record is a `Record`, what keeps the projection a `Projection`. The cases it answers are Protocol's `follower/follow-cases.json`. |
| `lanes` | `Lanes`: work done one at a time for each key, the keys' lanes side by side, and work that runs alone once every lane is still. |
| `catalog` | `resources` and `conversations`: every resource of the catalog, and every conversation, each read over the bus a page at a time, asked again while the Archivist does not answer yet. |
| `knowledge_base` | `confirmed`: whether the knowledge base the service is configured for is the one that answers, asked over the bus; `confirmed_at_the_gateway`, which asks it on a stream of its own and closes that; and `log_confirmed`, the line it writes when it is. |
| `connect` | `connected`: what the service cannot start without, waited for a minute and no longer; and `graph_connected`, its graph database so waited for, until it is told to stop. |
| `content` | `Content`, a resource's bytes and their content type, and `ContentReads`, what reads them. |
| `archivist` | `Archivist`: a resource's bytes, its annotations (`AnnotationReads`) and the record by position, read from the Archivist's own surface as the service's own account (`Authorizes`; the SDK's `ServiceToken` is one). It is a `Record`. |
| `health` | `bind_health`: the service's `GET /health`, its port taken first and answered once told to serve, what it says asked afresh for each request; and `serve_health`, both at once, for a service that takes its port when it is ready to answer. |
| `stream` | `naming`: a stream at the gateway, as the service's agent, that names the channels it is handed. |
| `stopping` | `told_to_stop`: a token cancelled once the process gets SIGTERM or SIGINT. |
| `testing` | What a service's boot tests run it with, behind the `testing` feature: the service as a process, a port held for it to take, its health asked for, its issuer, its gateway, its knowledge base and its stores stood in for over HTTP, and what it dials and gets no answer from. No binary turns it on. |

It names no driver's crate and no vendor's (NATS's, Qdrant's, PDFium's):
[`check-dependency-boundaries.sh`](../scripts/check-dependency-boundaries.sh)
refuses one in its dependencies.
