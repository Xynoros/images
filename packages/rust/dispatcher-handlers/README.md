# xynolog-dispatcher-handlers

What the dispatcher answers, and the job queue it keeps jobs in, as a
contract with no broker in it.

**Not published.** It is a crate of this workspace, built into the
[dispatcher](../../../dispatcher/README.md). Its queue is a trait,
`JobQueue`. The one the service runs is
[`xynolog-dispatcher-jetstream`](../dispatcher-jetstream/README.md)'s, which
the dispatcher's binary hands to these handlers.
`scripts/check-dependency-boundaries.sh` holds that this crate links no NATS
client.

| Module | What it holds |
|---|---|
| `handlers` | `Handlers`: the twelve channels, each frame decoded, acted on, and answered with the reply it owes |
| `line` | The line that everything which changes a job stands in: one request at a time, in the order they came. Nothing else writes a job |
| `decisions` | What a request makes of the job it names, by how the job stands |
| `log` | How a job stands by the log of its resource, as the Archivist answers |
| `transitions` | What each change makes of a job's record |
| `turns` | Whose turn it is: which pending job a claim is given, which are passed over, and who holds what. It holds a little of each job, and every implementation of the queue goes by it |
| `progress` | What holders report of their progress, and how often it is written |
| `checkpoint` | A checkpoint merged into a record, of the job's own units: finished ones by union, and a cursor replaced only by one that got further |
| `queue` | `JobQueue`: what a queue must provide, whatever holds it. Records written over what was read, each account's workers, abandoned work delivered again, announcements, and retention |
| `admission` | What `job:create` and `job:ask` check, in order, and the record each admits |
| `room` | How large a job can get: what is counted for it when it is admitted, and how much of what its holder says there is room for |
| `archivist` | What the Archivist is asked: to append what becomes of a job, and the knowledge base's vocabulary |
| `on_the_bus` | What is said on the bus and how what is heard there is answered: each announcement, and the reply to each request. One the gateway does not take is logged, and the next is sent |
| `refusal` | Why a request is refused, as its failure says it |
| `record` | A job's record: which of two is the later, how long a queue keeps it, and how a client is given it |
| `message` | How large a message is, as the gateway is sent one |
| `clock` | The times a record states, and how long ago one was |

What each of them does is in Protocol's
[JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md).
Most tests here are below the bus: what the handlers make of a frame, over a
queue that records what it is asked, a frame a gateway would have refused
among them, and what each change writes over a job's record.
`tests/turns.rs` and `tests/transitions.rs` run Protocol's tables.
`tests/on_the_bus.rs` and `tests/vocabulary.rs` are over a transport with no
wire, which can refuse what is sent on it and lose an answer.
