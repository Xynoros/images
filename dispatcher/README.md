# xynolog-dispatcher

**Who has which job, and how it ended.** The dispatcher owns a knowledge base's job queue: whoever
does a job, a person or a [worker](../worker), takes it here, says here how far they are, and ends
it here. It is a Rust service. It serves `GET /health` on port 24105 and nothing else; all its real traffic is
the gateway's [bus](https://github.com/xynolog/protocol/blob/main/contract/EVENT-BUS.md). The launcher (`xynolog start`) starts it.

| | |
| --- | --- |
| Image | `ghcr.io/xynoros/xynolog-dispatcher` |
| Port | 24105 (`/health`, and nothing else: everything it answers is on the bus) |
| Command | `/usr/local/bin/xynolog-dispatcher --config /etc/xynolog/dispatcher.json` |
| Code | Rust: [src](src) in this directory, and its crates [dispatcher-handlers](../packages/rust/dispatcher-handlers/README.md), [dispatcher-jetstream](../packages/rust/dispatcher-jetstream/README.md) and [steward](../packages/rust/steward/README.md) |
| Specification | [protocol/contract/JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md), and [STEWARD.md](https://github.com/xynolog/protocol/blob/main/contract/STEWARD.md) of the Steward |
| Judged by | [protocol/conformance/ocaml/dispatcher](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/dispatcher/README.md) and [steward](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/steward/README.md) |
| Published | to no package index: the image only |

## What it does

It answers twelve channels. A job is asked for (`job:create`, and `job:ask` for a rule), taken by
its id or claimed from the queue (`job:take`, `job:claim`), reported on (`job:report-progress`,
`job:checkpoint`), ended (`job:settle`), and asked to stop (`job:cancel-requested`). Its workers are
listed (`job:register-workers`, `job:workers-requested`). And the jobs the queue has are read, one at
a time or a page at a time (`job:status-requested`, `job:list-requested`): every open one, and each
that ended within the retention window (`timing.retentionMs`). It performs none of them.

**It alone says who holds a job, and only its holder can end it.** Anybody who can sign in may take a
job that was not asked of somebody else by name, and may keep it for as long as they like: no clock
takes a job back.

**The record has it first.** Before the queue says that a job was given to somebody, asked to stop
or ended, the [Archivist](../archivist) has appended it to the log of the job's resource
(`job:append`). Nothing is appended of a job that is only asked for. A dispatcher that stops between the two finds out from the log how the job stands.

**It tells everyone how each job stands.** Each change it writes of a job, but for a checkpoint,
is announced on `job:announce` with the whole job, and so is the queue's letting go of one, which
is the last said of it. A client that lists the jobs and then takes what it hears has them all as
they are, and asks for none again. An announcement the gateway does not take is sent again, with the
job as it stands by then, when the queue next extends its leases (`timing.ackWaitMs / 4`): the lease
on a job that has ended is kept until its end is announced, so a dispatcher that starts in the
place of one that stopped announces it.

**It hands out what people asked for first, oldest first,** and then what a rule asked for, newest
first. A `mark` job waits in the queue while a job that makes its resource's text is open, and
nobody asks again: it is handed out once that job is over
([JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md)).

**A control plane, not a conduit.** Content bytes and the resulting annotations never flow through
it. A worker claims a job here, reads content through the [gateway](../gateway), writes annotations
to the [Archivist](../archivist) over the bus, and tells the dispatcher only how the job ended.

**Anybody's worker can do a job.** One that is not ours reaches the dispatcher over the bus with an
account of its own, and needs nothing else: no role, no broker credential, no knowledge-base mount.

### What it is made of

Four crates of the repository's Rust workspace. The first three are split so the broker stays behind an interface, and the fourth is the [Steward](#the-steward-runs-beside-it):

| Crate | Path | What |
| --- | --- | --- |
| `xynolog-dispatcher-handlers` | [`packages/rust/dispatcher-handlers`](../packages/rust/dispatcher-handlers/README.md) | The `JobQueue` trait and the twelve handlers, generic over the queue: the order requests are answered in, what each makes of a job, and what the Archivist is asked first. It sends the announcements and the replies over whatever transport it is given. No NATS in its dependencies: `scripts/check-broker-boundary.mjs` checks it. |
| `xynolog-dispatcher-jetstream` | [`packages/rust/dispatcher-jetstream`](../packages/rust/dispatcher-jetstream/README.md) | The queue on JetStream: the one implementation of the trait, and the only code here that names the broker (`lint:broker-boundary`). It has the queue's clocks: the leases, retention, and what is yet to be announced. |
| `xynolog-steward` | [`packages/rust/steward`](../packages/rust/steward/README.md) | The Steward. It links neither of the two above, nor a broker's client (`scripts/check-dependency-boundaries.sh`). |
| `xynolog-dispatcher` | [`src/`](src) | The binary: reads its document, signs in, opens the queue, and has the handlers' crate answer the bus through the SDK's bus client (`xynolog`) over its HTTP transport (`xynolog-http-transport`), with `xynolog-observability`'s telemetry and `xynolog-logging`'s log lines, and answers `GET /health` through `xynolog-service`'s health endpoint. |

## The Steward runs beside it

The dispatcher answers what it is asked, and starts no job of its own accord. What a knowledge base
must have, and has not, is the Steward's to notice: it goes by Protocol's rules, such as that every
resource has its text, and asks for the job that makes it so. It runs in this process, on a stream
of its own, with the same service account. Neither calls the other: the Steward asks over the bus,
with `job:ask`, and hears of its jobs there, as anyone does. What ends one of them ends the process,
and the supervisor starts both again.

## What it talks to

Three things, and nothing else:

- **The gateway's bus**, in and out. SSE (server-sent events) in for its twelve channels and the
  replies of what it asks the Archivist; `POST /bus/emit` out for those requests, for every reply,
  and for `job:announce`, which is also what wakes a worker that is parked.
- **The messaging broker (NATS JetStream), directly**, for the queue itself. Job state lives
  in JetStream, in the layout [protocol/specs/src/jobs/storage.json](https://github.com/xynolog/protocol/blob/main/definitions/tables/jobs/storage.ml)
  states, so the dispatcher holds no state tree and mounts nothing.
- **The Archivist, over the bus**, to have what becomes of a job recorded, for the resources the
  Steward looks at and the events of their logs, and for the two validations `job:create` and
  `job:ask` make: the knowledge
  base's registered entity types (`browse:entity-types-requested`) and tag schemas
  (`browse:tag-schemas-requested`). It asks the service that owns those projections rather than
  mounting them. The one piece of knowledge-base vocabulary that travels the control plane is
  the resolved tag schema, embedded into a tagging job's params beside its `schemaId` so the
  worker stays independent of the registry.

## What a claim is answered

A claim names a worker of the account's own list. It is given the job whose turn it is among those
that worker does, or is answered on `job:claim-failed` with a code:

- `none-pending`: no job waits for this worker. It parks until one is announced.
- `not-registered`: the account's list has no such worker. An SDK says its list again.
- `peer-unavailable`: the Archivist or the broker did not answer in time. Nothing changed.

A worker that asks again after an answer it never got is given the job it already holds.

## Exactly one per knowledge base

The dispatcher subscribes to the bus as a fan-out client, like every sidecar — not as a
competing-consumer group. A second dispatcher on the same knowledge base would also receive
every request, and answer it too. The launcher runs one; nothing in the service enforces it.
Workers, by contrast, may be many: the dispatcher answers one request at a time, and gives a job to
one of them.

## Configuration

One document, `DispatcherConfig` in [protocol/specs/](https://github.com/xynolog/protocol/blob/main/definitions/schemas/dispatcher/dispatcher_config.ml),
at the path `--config` names. The launcher writes it, resolved, and mounts it where the image's
`CMD` passes it: `/etc/xynolog/dispatcher.json`. Started without `--config`, or with a path that
names no file, the dispatcher refuses to start and says which; a document that is not its schema's
is refused for its first fault, named by the way to its member. **Secrets are never values in it:**
a field that needs one names the environment variable holding it.

Every other variable it reads, what sets it and what it changes, is in
[`protocol/specs/src/service-environment/variables.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/service_environment/variables.ml).
Among them:

- **`XYNOLOG_OIDC_CLIENT_ID`** / **`XYNOLOG_OIDC_CLIENT_SECRET`** — this process's own service
  account at the knowledge base's issuer. It exchanges them for an issuer token, which is its
  bearer at the gateway.
- `XYNOLOG_BUS_LOG`.
- The telemetry variables.

## What the image carries

The binary, at `/usr/local/bin/xynolog-dispatcher`, with `tini` and the shared
[supervisor](../packages/rust/supervisor/README.md). Of Alpine it has only what those need
(`shared/runtime/Dockerfile`): no shell, and nothing to install a package with. It runs as the
user `xynolog`, carries no source, and builds, installs or fetches nothing at start.

## Working on it

The judge of all three crates is the black-box suite in
[`protocol/conformance/ocaml/dispatcher`](https://github.com/xynolog/protocol/tree/main/conformance/ocaml/dispatcher), which drives the binary as
a process on the wire (`make test-service-suites`).

The suite reaches the dispatcher through a gateway, which refuses a payload that is not its
channel's before it is published. What the dispatcher does with a frame, or a stored record, that
does not decode is therefore held below the bus, by the crates' own tests:
[`dispatcher-handlers/tests`](../packages/rust/dispatcher-handlers/tests), the handlers over a queue
that records what it is asked, and the unit tests of
[`dispatcher-jetstream/src/lib.rs`](../packages/rust/dispatcher-jetstream/src/lib.rs). So is what
each change keeps of a job and what it drops
([`dispatcher-handlers/tests/transitions.rs`](../packages/rust/dispatcher-handlers/tests/transitions.rs));
what is written where the record and the queue part, or a request waits for an Archivist that says nothing
([`dispatcher-handlers/tests/completion.rs`](../packages/rust/dispatcher-handlers/tests/completion.rs) and
[`line.rs`](../packages/rust/dispatcher-handlers/tests/line.rs));
which job is announced next, and when a lease can be settled
([`dispatcher-jetstream/src/announcing.rs`](../packages/rust/dispatcher-jetstream/src/announcing.rs));
and what is done when the gateway does not take what is sent
([`dispatcher-handlers/tests/on_the_bus.rs`](../packages/rust/dispatcher-handlers/tests/on_the_bus.rs)).

## Building it

From the repository root:

```bash
make dispatcher
```

It is tagged `ghcr.io/xynoros/xynolog-dispatcher:local`. The images it is built from, the Rust
toolchain's and the one it runs on, are arguments of the Dockerfile, each named for its entry in
[`ci-images.json`](../ci-images.json), and the publish workflow takes the same ones
([`scripts/image_arguments.py`](../scripts/image_arguments.py)). The
[Dockerfile](Dockerfile)'s build stages are the gateway's,
the Archivist's, the Weaver's, the Librarian's and the Worker's too, and build all
six binaries; its toolchain and recipe stages are the Smelter's as well (`lint:rust-images`). A built image is
held to
[`scripts/check-document-image.sh`](../scripts/check-document-image.sh):
no source and no Node in it, and, with no configuration document mounted, a prompt refusal
that names the document it cannot read.

## Related

- [protocol/contract/JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md) — what it does, channel by channel
- [protocol/contract/WORKER-CONTRACT.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-CONTRACT.md) — the worker's side, which every SDK has
- [xynolog-worker](../worker) — the executor, and a client of this service
- [xynolog-archivist](../archivist) — keeps the record: the bytes a worker reads through the gateway, and the annotations it commits
- [Container Topology](https://github.com/xynoros/docs/blob/main/operator/CONTAINER-TOPOLOGY.md) — where it sits in the fleet
- [Authentication](https://github.com/xynoros/docs/blob/main/operator/administration/AUTHENTICATION.md) — the service-account
  requirements an issuer must meet
