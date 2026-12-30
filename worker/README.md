# xynolog-worker

[![codecov](https://codecov.io/gh/xynolog/images/graph/badge.svg?component=image-worker)](https://app.codecov.io/gh/xynolog/images/components)

**The worker claims queued jobs and does them**: the detection passes and the generation, which
it asks a model for, and the reading of a PDF for its text, which it does itself. It is the
long-running work that a request cannot wait on. It is a Rust
service, answers for its health on port 24100, and is started by the
[launcher](https://github.com/xynolog/cli/blob/main/README.md) (`xynolog start`) as a shared service: one worker
serves every knowledge base on its list at once, each apart from the others.

| | |
| --- | --- |
| Image | `ghcr.io/xynolog/xynolog-worker` |
| Port | 24100 (`/health`, and nothing else) |
| Command | `/usr/local/bin/xynolog-worker --config /etc/xynolog/worker.json` |
| Code | Rust: [src](src) in this directory, and its crates [worker-agent](../packages/rust/worker-agent/README.md), [worker-jobs](../packages/rust/worker-jobs/README.md), [pdf-text](../packages/rust/pdf-text/README.md), [pdfium-reader](../packages/rust/pdfium-reader/README.md), [tesseract](../packages/rust/tesseract/README.md) and [typst](../packages/rust/typst/README.md); and the program [pdfium](../packages/rust/pdfium/README.md) |
| Specification | [protocol/contract/WORKER-SERVICE.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-SERVICE.md) |
| Judged by | [protocol/conformance/ocaml/worker_service](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/worker_service/README.md) |
| Published | to no package index: the image only |

What the worker does is written rule by rule in
[WORKER-SERVICE.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-SERVICE.md), and the
[worker-service conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/worker_service/README.md) holds an
implementation to each rule. This page is the image, and how it is run.

## What it does

It runs a job by its `jobType`. A `mark` job is a highlighting, commenting, assessing,
linking or tagging pass over a resource, as its motivation names. A `yield` job makes a
resource, by generation, or gives a resource its text, as its `yields` says. For each, it
claims the job, asks its model or reads the file, hands over what that gives, and reports
where the job stands.

A `mark` job reads its resource first, by its text. A PDF that has none yet can't be marked. While
a job is there to make that text, the worker gives the `mark` job back, and it is handed out again
once the text is made. When none is, the job fails, and says why there is no text. A generation doesn't read its source: its model is told of
it by the context in the job. Once the new resource is made, it reads what its citations need, the
annotations they cite, so that each citation leads to the passage its annotation marks. A PDF it
made it gives its text there and then.

## Giving a PDF its text

A job for a text reads the PDF its resource displays, and adds the text to the resource: the
words, and where on its page each is. A page that has no words of its own is a picture of one, so
its images are read, in the language that the resource states, and in English where it states
none. A PDF that has no text to give, being encrypted, too large, or a scan in a language that
`tesseract` has no data for here, is added as declined, with the reason, so that nobody asks
again. A job that finds the text already there, or the PDF since replaced, ends well and adds
nothing.

A PDF is somebody else's file, and may crash what opens it, or have it run without end. So:

- **It is opened by programs of their own**, never by the worker: `xynolog-pdfium`, which has
  PDFium, and `tesseract`, which reads images. Each is started for one question about one
  document, kept to a time and a memory, and kept from the worker's keys, from the network and
  from other processes ([`xynolog-bounded-program`](../packages/rust/bounded-program/README.md)).
- **One that ends early is started again once.** A PDF that ends it again fails its job, and the
  worker goes on to the next. That says nothing of the PDF, so none is declined for it.
- **A document has a time of its own**, which grows with its pages and its pictures. One that
  takes longer fails its job.
- **A job that failed so is tried once more at most**, from the first page.
- **One such program is under way at a time**, whichever engine or knowledge base it is for, and
  one picture is held at a time.
- **A PDF is on the disk while it is read, and not in memory.** It is written, as it comes, to a
  file with no name in the directory for temporary files, `/tmp` in the image, and is gone once
  the job is done with it, or the worker ends. So that directory has to be on a disk with 500 MiB
  free for each knowledge base, and not in memory, as a `tmpfs` is.

## What it talks to

At each knowledge base its document names:

- **The issuer**, to sign in as its account there.
- **The bus**, through that knowledge base's gateway. SSE in, for `job:announce`, which says
  that a job waits or that one is to stop, and for the replies to what it asks. `POST /bus/emit`
  out, for the list of its workers, for claims, for where a job stands and how it ended, for the
  annotations it commits, and for the resource, the annotations and the jobs a job reads.
- **The [gateway](../gateway/README.md)**, for a resource's bytes and its text
  (`GET /resources/{id}`), the documents it generates (`POST /resources`), and the texts it adds
  (`POST /resources/{id}/representations`). The gateway is the only address of the knowledge base
  it holds.

And **an inference provider** for each engine that has a model. One that reads files reaches
nothing else.

**It pulls.** Whenever an engine is idle (at its start, when a job of its has ended, when a job it
does is announced while it is parked, when its stream opens again) it asks the
[dispatcher](../dispatcher/README.md) for the next job among those it does, and parks when told
nothing is pending. An announcement wakes it and reserves nothing. The dispatcher alone says who
holds a job, so several workers can run against one queue without coordination.

## An agent at each knowledge base, an engine for each model and one that reads

The worker is **an agent at each knowledge base** of its document: there, the account its
entry's `identity` names at that knowledge base's issuer, signed in once. The token the issuer
grants is its bearer at that gateway, and the DID the gateway names it by
(`GET /api/users/me`) is what that bus stamps on every event it emits. The account needs no role:
whoever can sign in may do a job. Each knowledge base has its own sign-in, stream, workers and
limits, and none waits on another.

At each it runs **one engine for each entry of that knowledge base's `engines`**: a provider
and a model, and the jobs it does with that engine there; or, with no model, `reads`, the types of
file whose text it gives a resource. The engines of one knowledge base
work at once, over the agent's one stream there, and each holds one job at a time. Two
knowledge bases that name one engine share its provider's client.

**Each engine is a worker there**, and the agent lists its workers as it starts: the jobs each
does, its engine, and, once its provider has said them, the model's limits. The dispatcher keeps
the list, and answers it to whoever asks what can be done in the knowledge base
(`job:workers-requested`). An engine claims before its limits are known, and is listed again when
they are.

An engine is no part of who the agent is. It is what the agent does a job with, which the
worker states as the job's `instrument`: the engine's model and provider, the temperature where
the requests to the model carry one, and, of a generation, the length asked for in tokens; or,
of an engine that reads files, its programs, each with its version. It
is stated with each batch of annotations, with the document uploaded or the text added, and as
the job's work ends, however it does. A job given back because the service stops, or failed because
its work at the knowledge base ends or its params are not its type's, states none. Who did the job
is the agent whose token each of those is sent under. An annotation the worker sends names neither
the agent nor the engine: the knowledge base sets its `generator` as it records it, and shows
on it the `instrument` its commit stated.

What the agent is called at a knowledge base is that issuer's to say: it is the `name` in the
agent's token, which the gateway passes on to the record when the agent first lists its workers, and
readers name the agent from it, as they name a person. The worker says no name.

At each knowledge base, once it has signed in, it first asks which knowledge base it is
(`browse:kb-requested`), as every Xynolog service does: on a stream that names nothing the agent
answers, and again while the Archivist is not there to answer. It goes on only at the domain its
entry names. Then it opens its own stream there, lists its workers, and claims for each.

## One knowledge base's trouble is its own

Each knowledge base is `starting`, `working` or `refused`, and what happens at one happens
there alone.

- **Refused**: its issuer refuses the sign-in, or its gateway refuses to name the agent, with
  an answer the SDK does not try again; it answers `browse:kb-requested` with another domain,
  or with `browse:kb-failed`. It is said once in the log (`Knowledge base refused the worker`, at `error`), its
  stream is closed, and it stays refused until the service is started again.
- **Trouble**: a sign-in that gets no answer, or one the SDK would try again; no answer to
  `browse:kb-requested` in time, or none for as long as it is asked again; its stream closed
  for good; a held job that stalls. Its work
  ends, each job still held there fails, and it is started again, signed in afresh, after the
  SDK's `reconnectMs`, twice that each further time up to `maxReconnectMs`
  (`Knowledge base in trouble — starting it again`, at `warn`, with `waitMs`). A stream that
  drops is not trouble: the SDK opens it again by itself.

A claim or a list of workers that is refused is logged, and refuses nothing else: the engine asks
again when it next would.

When every knowledge base has refused it, the service exits with status 1. If none was ever
confirmed it says so on stderr as it says every refusal to start; if one was, its log has
said each refusal already.

## Nothing wedges, nothing restarts from zero

Each call to the model is given **ten minutes**. A job reports where it stands every fifteen
seconds while it waits for its model, and while a commit waits for the record. A held job that stalls fails, and its knowledge base is started again, loudly.
**No clock takes a job back from the worker.** A worker that was killed says at its next start which
workers it has, is told which jobs they still hold, and fails those, so that each is tried again
([JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md)).

**A job that is asked to stop is given back** at the next place it can stop, with the units it
finished; one that had finished its last by then is completed. A service that is told to stop says
that it takes no more jobs and gives back what it holds, so that somebody else can go on from the
last checkpoint. A document that was sent to the gateway already is finished first.

A text is asked about in pieces sized from the model's limits. A piece whose answer cannot
be used for its size is **asked again in halves** before it is allowed to fail the job.

When a job does fail, the service classes the failure:

- **deterministic**, when an identical retry cannot succeed: not retried;
- **`withheld`**, when the provider withheld its answer (a refusal, a content filter): not
  retried, and read as the provider's choice, not as the job breaking;
- **transient**: retried, and the retry **resumes from the checkpoint** the failed attempt
  left, paying only for what is left.

## What it reports

With `OTEL_EXPORTER_OTLP_ENDPOINT` set it exports, as `xynolog-worker`, the rows
[`protocol/specs/src/service-telemetry/telemetry.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/service_telemetry/telemetry.ml)
lists for the worker: a span and an outcome for every job, every generation, and every
detection call with its items, tokens and anchoring outcomes (the `xynolog.detection.*`
metrics), so a run's cost, yield and precision can be queried. Its own spans and metrics
name, as `xynolog.kb`, the knowledge base whose job it was; what a provider's driver
counts of a generation (`xynolog.inference.*`) names none.
See [Observability](https://github.com/xynolog/docs/blob/main/operator/administration/OBSERVABILITY.md) for the full
inventory and where the metrics flow.

## Configuration

A JSON document, named by `--config` (the image passes `/etc/xynolog/worker.json`), whose
schema is [`WorkerConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/worker/worker_config.ml). The worker
defaults nothing in it.

| Member | |
| --- | --- |
| `knowledgeBases` | the knowledge bases it serves, at least one, no two of one `domain`; each as below |
| `knowledgeBases[k].domain` | the domain that knowledge base says it is |
| `knowledgeBases[k].gatewayUrl` | its gateway's URL |
| `knowledgeBases[k].identity.issuer`, `.clientId` | the issuer its account there signs in at, and the client that account is |
| `knowledgeBases[k].engines` | its engines: each a provider and a model, the jobs it claims with it there, the provider's address, and the variable holding its key; or `reads`, the types of file whose text it gives a resource |
| `modelCatalogue` | the path of the model catalogue |
| `port` | the health port |
| `logLevel`, `logFormat` | how it logs |

It reads no configuration of a knowledge base: the launcher resolves the shared WorkerPool
document and the Inference document of each local knowledge base on the worker's list
([Configuration](https://github.com/xynolog/docs/blob/main/operator/administration/CONFIGURATION.md#the-worker)) into this
document for the worker it starts, and a worker started some other way is given the same
document.

Its environment is `XYNOLOG_OIDC_CLIENT_KEY`, the RSA key it proves itself with at every
knowledge base, and each variable its document names, such as `ANTHROPIC_API_KEY`. Each
knowledge base's issuer holds the key's public half on the client that knowledge base's
`identity.clientId` names. No secret is sent: each sign-in carries an assertion signed with the
key. It mounts nothing but the document.

Started without `--config`, with a document that does not validate, that names one domain twice
or that has a model give a text, without the key, with a named variable unset, or, where an engine
reads files, without a program that says which it is, it refuses to start before it dials
anything: one line on stderr that begins `[fatal] ` and says which, and exit status 1. The
[service catalog](https://github.com/xynolog/docs/blob/main/operator/services/OVERVIEW.md) states this beside the other
services.

`GET /health` answers once a knowledge base is confirmed, with a
[`WorkerHealth`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/worker/worker_health.ml):
`{"status": "ok", "knowledgeBases": [...]}`, each knowledge base in the document's order with
its `domain` and `state` (`starting`, `working` or `refused`), and, while it is `working`, the
agent's `did` there and its `engines`. Each engine is its `engine` (`provider` and `model`, and
none for one that reads files), the `jobs` it claims, and what its claims say of themselves: `lastQueuedEventAt`,
`lastClaimAt`, `lastFinishedAt` and `lastActivityAt`, each an instant or `null`, `activeJob`,
`null` or the held job's `jobId`, `type` and `since`, and `jobsCompleted`.

## What the image carries

The binary, at `/usr/local/bin/xynolog-worker`, with `tini` and the shared
[supervisor](../packages/rust/supervisor/README.md). Of Alpine it has only what those and the
programs below need (`worker/runtime.Dockerfile`): no shell, and nothing to install a package
with. It runs as the user `xynolog`, carries no source and no Node, and builds, installs or
fetches nothing at start. The image also carries the model catalogue, at
`/usr/share/xynolog/model-catalogue.json`, the path the launcher writes into `modelCatalogue`.

**Every provider's driver is in the binary**
([`xynolog-inference-drivers`](../packages/rust/inference-drivers/README.md)), so the image is
not rebuilt to be pointed at another provider. An engine of its document
([`WorkerEngineConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/worker/worker_engine_config.ml))
names one of `anthropic`, `google`, `ollama`, `openai` and `together`. The protocol also names
`llamacpp` and `vllm`, which this worker does not serve: a document that names either is
refused when the service starts. A model of `google`, `openai` or `together` is asked with
what the model catalogue says of it.

**Typst ships in the image** (pinned), at `/usr/local/bin/typst`, so generation can produce
PDFs with real page geometry rather than recovered coordinates. The worker runs it as a
program, and links no library of Typst's.

- Its version is pinned in [`ci-images.json`](../ci-images.json), since where a citation is
  recorded to be on a page follows from that version's layout. [NOTICE](NOTICE) names the version
  too, and no check compares the two: change both at once.
- Its fonts are the ones that the program has in it, which [NOTICE](NOTICE) lists. The image has
  no other, so a script that they lack, such as Chinese, has no font.

**What reads a PDF ships in the image**: `xynolog-pdfium`, built from this repository, at
`/usr/local/bin/xynolog-pdfium`; the PDFium it links, pinned, at `/opt/pdfium`; and Alpine's
`tesseract`, which is found on the `PATH`, with Alpine's English data and
[data for every other language](../packages/rust/tesseract/README.md#the-language-data) of the
SDK's, pinned, in `/usr/share/tessdata`. No start needs them but one whose document has an engine
that reads files. [How each moves to a newer version](#a-newer-reader-of-pdfs) is below.

One of the three runs at a time, for the whole of the worker: it may use three quarters of the
memory a Worker is given.

### A newer reader of PDFs

| What | Where its version is stated | What tells of a newer one |
| --- | --- | --- |
| PDFium | `build` in [`pdfium.json`](../packages/rust/pdfium/pdfium.json) | [pdfium-binaries' releases](https://github.com/bblanchon/pdfium-binaries/releases), several a month; [Chrome's](https://chromereleases.googleblog.com/) say which holes were closed in PDFium |
| Every language's data but English | `commit` in [`languages.json`](../packages/rust/tesseract/languages.json) | [tessdata_fast's commits](https://github.com/tesseract-ocr/tessdata_fast/commits/main) |
| `tesseract` and its English data | Alpine's packages, in [`runtime.Dockerfile`](runtime.Dockerfile) | Nothing has to: each new Alpine brings them, and so does [taking its fixes at once](../scripts/README.md) |

Dependabot follows neither of the first two, since neither is a package of a kind it knows, so
somebody has to look. For PDFium that matters, since it opens strangers' files. The language data
needs no schedule: none of the files that the image has was changed after February 2018.

To move one that is pinned:

1. State the new build or commit in its file, and the SHA-256 of each file there. A digest is
   taken of what was downloaded: `sha256sum <file>`. For PDFium, state its API too, the newest
   `pdfium_<n>` that pdfium-render has with no `n` above the build: as `api` in `pdfium.json`, and
   as the feature in [`Cargo.toml`](../packages/rust/pdfium/Cargo.toml).
2. Read what changed. The licence may have, and a language's data may come from somebody else than
   before, under terms of their own. [NOTICE](NOTICE) says what the image carries now. Compare what
   it lists under PDFium with the archive's `licenses` directory: no check does.
3. Run `make test-rust`. It fetches the new files and fails where one is not what its digest says,
   where a language has no data, where PDFium's API is not the one stated, and where one of the
   PDFs it reads gives another text than before. `scripts/check-notice-components.mjs` fails where
   NOTICE does not name what is fetched.
4. Read every text that came out otherwise beside its PDF, and state the new one only where it is
   no worse.

A text that a resource has already stays as it is: nothing reads a PDF again because its reader is
newer. Each text's record names what it was read with and in which version, the language data by the
start of its SHA-256, so it can be told which texts are of the older one.

## Working on it

Its crates are members of the Rust workspace in
[packages/rust](../packages/rust/README.md):

| Crate | What it is |
| --- | --- |
| `xynolog-worker`, [src](src) | The process: what it is started with, what it refuses to start on, the clients it makes, its health |
| `xynolog-worker-agent`, [packages/rust/worker-agent](../packages/rust/worker-agent/README.md) | Its agent at each knowledge base: how that stands, the jobs its engines claim, and how each ends |
| `xynolog-worker-jobs`, [packages/rust/worker-jobs](../packages/rust/worker-jobs/README.md) | What it does of a job: what it asks a model for, the pieces it asks about a text in, what it reads a reply as, the citations of what it generates, and the text it gives a resource |
| `xynolog-pdf-text`, [packages/rust/pdf-text](../packages/rust/pdf-text/README.md) | How a PDF becomes a text: every rule of it, and nothing that opens a file |
| `xynolog-pdfium-reader`, [packages/rust/pdfium-reader](../packages/rust/pdfium-reader/README.md) | Its reader of PDFs, which runs the program below |
| `xynolog-pdfium`, [packages/rust/pdfium](../packages/rust/pdfium/README.md) | The program that opens a PDF, and alone has PDFium |
| `xynolog-tesseract`, [packages/rust/tesseract](../packages/rust/tesseract/README.md) | Its reader of images, which runs `tesseract` |
| `xynolog-typst`, [packages/rust/typst](../packages/rust/typst/README.md) | Its PDFs: the `typst` program, run within the bounds of [`xynolog-bounded-program`](../packages/rust/bounded-program/README.md) to compile a source, and to say where each cited claim of it ended |

[`make test-rust`](../Makefile) runs every crate's tests. They ask no model: a job's work, and
what the binary's parts do around it, run over the SDK's doubles, with the dispatcher, the
record and the gateway played by the test; and the process runs against an issuer and a
gateway stood in for over HTTP, at each knowledge base its document names. The typst
crate's tests run the `typst` program, which `make test-rust` takes from the image the
[Dockerfile](Dockerfile) copies it from. What reads a real PDF is tested in a container that has
PDFium and `tesseract`, and [`make test-locked-down`](../Makefile) tries, in the built image, what
a PDF gets at that has taken its reader over. The
[worker-service conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/worker_service/README.md)
holds a built worker to
[WORKER-SERVICE.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-SERVICE.md)
(`make test-service-suites`).

## Building it

From the repository root:

```bash
make worker
```

It is tagged `ghcr.io/xynolog/xynolog-worker:local`. The images it is built from, the Rust
toolchain's and the one it runs on, are arguments of the Dockerfile, each named for its entry in
[`ci-images.json`](../ci-images.json), and the publish workflow takes the same ones
([`scripts/image_arguments.py`](../scripts/image_arguments.py)). The
[Dockerfile](Dockerfile)'s build stages are the gateway's,
the Archivist's, the dispatcher's, the Smelter's, the Weaver's and the Librarian's too, and build
all seven binaries (`lint:rust-images`). The
program that opens a PDF has a stage of its own, since it links PDFium, a shared library. A
built image is held to
[`scripts/check-document-image.sh`](../scripts/check-document-image.sh):
no source and no Node in it, with no configuration document mounted a prompt refusal that names
the document it cannot read, and the two programs that read a file.

## Related

- [WORKER-SERVICE.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-SERVICE.md) — what the worker does, rule by rule
- [WORKER-CONTRACT.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-CONTRACT.md) — the contract every worker keeps
- [JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md) — the job protocol, and the dispatcher's side of it
- [`xynolog-worker` skill](https://github.com/xynolog/sdk/blob/main/skills/xynolog-worker/SKILL.md) — building your own job-claim daemon
- [Adding a kind of job](https://github.com/xynolog/docs/blob/main/contributor/ADDING-A-JOB.md) — the path of a new kind of job through the spec, the SDKs, the dispatcher, this service, its suite and its rules
