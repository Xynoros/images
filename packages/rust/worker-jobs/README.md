# xynolog-worker-jobs

What the Worker does of a job: what it asks a model for, the pieces it asks
about a text in, what it reads a reply as, the citations of what it generates,
and the text it gives a resource.

**Not published.** It is a crate of this workspace, built into the
[Worker](../../../worker/README.md), whose agent
([`xynolog-worker-agent`](../worker-agent/README.md)) claims each job and hands it
over with the model its engine names, or with what reads a file. It asks through
[`xynolog-inference`](../inference/README.md)'s client, and reads through
[`xynolog-pdf-text`](../pdf-text/README.md)'s `ReadsPdfs`.
`scripts/check-dependency-boundaries.sh` holds that it links no driver, no
network crate and no exporter.

| Module | What it holds |
|---|---|
| `mark` | A `mark` job: a text asked about a piece at a time, and an annotation of each span the model proposes |
| `source` | The text of a job's resource, and how a span of it is built into an annotation |
| `generation` | A `yield` job for a resource: a document its model writes, as Markdown, plain text or a PDF, uploaded as a new resource, and a PDF's text with it |
| `text` | A `yield` job for a text: a PDF read, and its text added to the resource, or why it has none |
| `text_asked` | What the queue says of a text a resource does not have: whether a job is there to make it, and how the last one ended |
| `chunk_plan`, `chunk_size` | The pieces a text is asked about in, and the size of the next from what the last one cost |
| `prompts`, `answer_formats` | What a `mark` job says to its model, and what it asks to be answered in |
| `parsers`, `mentions` | What a reply is read as: the passages it proposes, and for a linking job the mentions |
| `citations`, `claim_search` | The citations of a generated text, and where a claim is in the text of a PDF made of it |
| `inference_call` | The bound on one call to a model |
| `instrument` | What a job is done with, as each of its messages states it |
| `languages` | What a model is told a language is called |
| `anchor_audit`, `telemetry` | What is counted and traced of the calls it makes and the spans it anchors |
| `failure` | How a job's work fails, and what is reported of it |
| `reports` | Where a job says where it stands |
| `said`, `numbers` | The lines a job logs, and a number as its words write one |
| `work` | What a job's work is done with, how it ends, and where it stands meanwhile |
| `testing` | With the `testing` feature: a client over the SDK's doubles, and jobs handed over by real claims |

Every position and every length counts Unicode code points.

What a Worker does of a job is in Protocol's
[WORKER-SERVICE.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-SERVICE.md).

## Tests

They ask no model: `tests/jobs` gives each job one the test scripts, and holds
what it asks, commits, checkpoints and reports, and how it ends. The files named
`…_cases` run Protocol's tables. A PDF's tests run the `typst` program.
