# xynolog-smelter

[![codecov](https://codecov.io/gh/xynolog/images/graph/badge.svg?component=image-smelter)](https://app.codecov.io/gh/xynolog/images/components)

**The Smelter keeps a knowledge base's vector index in step with its record**, the knowledge
base's event log: it gets the text of what changed, cuts it, and has it embedded. It is a Rust
service, and the Librarian searches the index it keeps by meaning. It serves `/health` on
port 24101, and nothing else: everything it does is on the bus and in the index. The launcher
starts it on `xynolog start`.

| | |
| --- | --- |
| Image | `ghcr.io/xynoros/xynolog-smelter` |
| Port | 24101 (`/health`, and nothing else: everything it does is on the bus and in the index) |
| Command | `/usr/local/bin/xynolog-smelter --config /etc/xynolog/smelter.json` |
| Code | Rust: [src](src) in this directory, and its crate [smelter-follow](../packages/rust/smelter-follow/README.md) |
| Specification | [protocol/contract/SMELTER.md](https://github.com/xynolog/protocol/blob/main/contract/SMELTER.md) |
| Judged by | [protocol/conformance/ocaml/smelter](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/smelter/README.md) |
| Published | to no package index: the image only |

## What it does

It follows eleven of the events a knowledge base records:

- **A resource**, new or copied, or given new bytes or an anchored text: it gets the text,
  cuts it into chunks, has every chunk embedded, writes the points (a point is one vector of
  the index, with what it was made from) and says what it decided.
- **An annotation**: it embeds the text the annotation quotes. The annotations of one resource
  that are waiting together are embedded in one request.
- **Archiving** takes a resource's points out.
- **A tag** rewrites the entity types a resource's points carry, and **a change to an
  annotation's body** those its point carries, each with nothing embedded.

**The index states what made it**: the embedding provider's type and its model, and the two
numbers a text is cut by. A Smelter that starts on an index made by another model or another
cut, or on one that states nothing, clears it and indexes everything again. A resource whose
bytes give no text is remembered in the index as skipped, by its bytes and their media type,
so that a start does not read it again.

It answers no command.

## Where a text comes from

**A resource's text is its bytes, decoded, or its anchored text.** A Markdown file is its own
text. A PDF is not, and neither is any other file of a type whose text has to be derived: what
is indexed of one is its *anchored text*, a representation of the resource that says what text
it has and where each word is.

**The Smelter makes none, and opens no such file.** A person or a job adds the text, and the
Smelter indexes the one that was read from the bytes the resource has now, whoever added it
and whatever it was read with. A text somebody corrects takes the place of the one before it,
in the search too. Every point says which bytes and which anchored text it was made from, and
whether that text was read from pixels.

**Until a resource has a text of the bytes it has, nothing is decided of it.** A PDF that was
given new bytes is found by its old passages until somebody adds the text of the new ones.
Nothing is signalled, and a start plans nothing of it.

## What it talks to

- the gateway, for the bus;
- the Archivist, for a resource's bytes, its anchored text and its annotations, and the record
  read by position;
- its embedding provider;
- the vector index.

**The bytes arrive as they are stored**, from the Archivist's `GET /resources/{id}/content`:
every point carries the checksum of the bytes it was made from, so anything that changed them
on the way would break the check that tells a start what to index again. An anchored text is
asked for by its own checksum, and one whose file has other bytes than the record says is not
used.

## Readers wait on its signal

For each resource it decides on it emits `smelt:settled`: the resource, the checksum of the
bytes it has, and `indexed`, or `skipped` with the reason. A reader that has just seen bytes
recorded waits on that signal to know the index has caught up with them. An archived resource
is not indexed, and nothing is signalled of it until it is unarchived.

**Bytes it could not read are no decision.** Nothing is signalled and the index is left as it
was; the failure is in the log, and whoever waits is left to the end of its own wait.

## When it starts

It reads its document, signs in, asks the knowledge base which it is, reaches the vector index,
opens its stream of the record and begins following it, and opens its health port.

**It serves the knowledge base its document names, and no other.** Before it reaches the
vector index it asks the knowledge base which it is (`browse:kb-requested`), and asks again
while the Archivist is not there to answer. Where the knowledge base says it is another, the
Smelter refuses to start naming both by their DIDs, and where it cannot say, the Smelter
refuses saying why. Either way it has touched no collection.

**It follows the record as every follower of it does**: a cursor for each resource's log, kept
in the file its document names on the container's own disk, and a sweep of the record at its
start and each time its stream of the record opens after a drop, which takes what the stream
did not deliver. It follows no conversation's log: a message of one, and a text a model was given
in it, are resources, indexed from their own.

**A resource no cursor names at its start is started by a reconcile.** After a
`xynolog start`, which makes the container again, that is every resource. A reconcile
compares what the index holds with what the catalog says the knowledge base holds, and does
the work that brings them together. So an index that was cleared is mended by starting it; an
index made anew has it forget its cursors.

`/health` answers for the Smelter alone, and asks nothing of the gateway or the vector
database to answer. It reports:

- the DID of the knowledge base it serves;
- how it follows the record: the sweep, the logs a failure has stopped, the events refused,
  the stream's drops;
- how many events it has applied;
- how the reconcile ended, and what it came to;
- what its index is made by.

**A reconcile that fails does not end the service.** The failure is said in the log and at
`/health`, the Smelter goes on applying what arrives, and its start is begun again.

**The index is made as wide as the model's vectors.** Where the index has to be made, the
Smelter asks its provider for one vector to learn the width. A provider that is still
starting, or still fetching the model, is asked again; one that does not answer within a
minute ends the start.

## Configuration

It reads one document, the protocol's
[`SmelterConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/smelter/smelter_config.ml), at the path
`--config` names. The launcher writes it for the Smelter it starts, resolved, and mounts it at
`/etc/xynolog/smelter.json`. Whoever starts a Smelter another way writes the same document.

| Member | |
| --- | --- |
| `kb` | the knowledge base it serves ([`KbIdentity`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/components/schemas/kb_identity.ml)): its name and its domain |
| `gatewayUrl` | the gateway: its route to the bus |
| `identity.issuer` | where its service account signs in |
| `archivist` | where the Archivist listens: the host and the port it reads from |
| `embedding` | the embedding provider ([`EmbeddingConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/embedding/embedding_config.ml)): its kind, its model, where it is reached, and, for a provider that takes a key, the name of the variable that holds it |
| `vectors` | the vector index ([`VectorsConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/vectors/vectors_config.ml)): its kind, where it is reached, and, for a Qdrant, the name of the variable that holds the token the Smelter presents to it |
| `chunking` | the two numbers a text is cut by: a chunk's size, and how much of it the next repeats |
| `cursorsPath` | the file its cursors are kept in, on the container's own disk |
| `port` | the port `/health` answers on |
| `logLevel`, `logFormat` | how it logs |

Nothing the document leaves out is supplied. Its environment is its service account,
**`XYNOLOG_OIDC_CLIENT_ID`** and **`XYNOLOG_OIDC_CLIENT_SECRET`**, and each variable its
document names: for a provider that takes a key, the one that holds it, and for a Qdrant,
the one that holds its token. It signs in as itself, and the
gateway names it by its account: `did:web:<the knowledge base's domain>:agents:<its subject at
the issuer>`. The model it embeds with is no part of who it is.

**Its telemetry goes where `OTEL_EXPORTER_OTLP_ENDPOINT` says**, as `xynolog-smelter`, naming
the knowledge base it serves by its DID (`xynolog.kb`): what every service says of its own
process, how many points its index holds (`xynolog.vector.index.size`), and a span for each
frame it sends and receives on the bus
([SMELTER.md § Telemetry](https://github.com/xynolog/protocol/blob/main/contract/SMELTER.md#telemetry)). The launcher sets the
endpoint for a stack it runs. Without it the Smelter exports nothing, unless
`OTEL_CONSOLE_EXPORTER=true` asks for its spans and metrics on stdout. Its log lines carry the
trace and the span they were written in.

Started without its document, without its account, or without a key or a token its document
names, it refuses to start: one line on stderr that begins `[fatal] `, and status 1. An index
of the kind `memory` is refused too: nothing else could search an index in the Smelter's own
memory.

**Its token may do anything in its Qdrant.** The Smelter makes its knowledge base's
collections, and deletes and makes them again when it makes its index anew, and Qdrant allows
that a token of global manage alone, so the Smelter's token reaches every knowledge base's
collections on the Qdrant it is asked of. The launcher mints it from the key it keeps for a
Qdrant it runs, and for one somebody else runs is handed it in the variable the stack's
`KnowledgeIndex` names (`spec.vectors.external.smelterToken`).
[The token cases](https://github.com/xynolog/protocol/blob/main/definitions/tables/vectors/token_cases.ml) state what it says.

## What the image carries

The binary, at `/usr/local/bin/xynolog-smelter`, with `tini` and the shared
[supervisor](../packages/rust/supervisor/README.md). Of Alpine it has only what those need
(`shared/runtime/Dockerfile`): no shell, and nothing to install a package with. It runs as the
user `xynolog`, carries no source, and builds, installs or fetches nothing at start.

## Working on it

Its two crates are members of the Rust workspace in
[packages/rust](../packages/rust/README.md):

| Crate | What it is |
| --- | --- |
| `xynolog-smelter`, [src](src) | The process: what it is started with, what it refuses to start on, the drivers it makes, its health |
| `xynolog-smelter-follow`, [packages/rust/smelter-follow](../packages/rust/smelter-follow/README.md) | What it does as it follows the record: the events it applies and what each does to the index, the work a start plans ([`reconcile-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/smelter/reconcile_cases.ml)), what made the index, and the lines it logs |

How it follows the record, what reads a resource's bytes and its annotations, how a text is
cut ([`chunk-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/text/chunk_cases.ml)),
and the vector index and the embedding providers are every Rust service's, in
[`xynolog-service`](../packages/rust/service/README.md),
[`xynolog-text`](../packages/rust/text/README.md),
[`xynolog-vectors`](../packages/rust/vectors/README.md) and
[`xynolog-vectors-drivers`](../packages/rust/vectors-drivers/README.md).

[`make test-rust`](../Makefile) runs every crate's tests.
The [conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/smelter/README.md) holds a built Smelter to
[SMELTER.md](https://github.com/xynolog/protocol/blob/main/contract/SMELTER.md) (`make test-service-suites`).

## Building it

From the repository root:

```bash
make smelter
```

It is tagged `ghcr.io/xynoros/xynolog-smelter:local`. The images it is built from, the Rust
toolchain's and the one it runs on, are arguments of the Dockerfile, each named for its entry in
[`ci-images.json`](../ci-images.json), and the publish workflow takes the same ones
([`scripts/image_arguments.py`](../scripts/image_arguments.py)). The
[Dockerfile](Dockerfile)'s toolchain, recipe and builder stages are the other Rust images'
(`lint:rust-images`). A built image is held to
[`scripts/check-document-image.sh`](../scripts/check-document-image.sh):
no source and no Node in it; and, with no configuration document mounted, a prompt refusal that
names the document it cannot read.

## Related

- [SMELTER.md](https://github.com/xynolog/protocol/blob/main/contract/SMELTER.md) — what a Smelter does, rule by rule
- [smelter conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/smelter/README.md) — holds a Smelter to
  each rule, as a process behind a real gateway, a real Archivist and a real Qdrant, with an
  embedding provider the suite plays
- [`xynolog-vectors`](../packages/rust/vectors/README.md) — the vector index and the embedding
  providers, and what the index holds
- [gateway](../gateway) — the bus it rides
- [Archivist](../archivist) — serves a resource's bytes and its anchored text
- [Librarian](../librarian) — searches the index it writes
- [Weaver](../weaver) — the other projection: the same shape, a graph instead of vectors
