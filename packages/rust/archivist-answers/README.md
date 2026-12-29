# xynolog-archivist-answers

What the Archivist answers, over the bus and over HTTP, and what it appends to
the record.

**Not published.** It is a crate of this workspace, built into the
[Archivist](../../../archivist/README.md), whose binary signs in, confirms the
gateway, opens the record, and hands it here with the transport and the port. It
keeps the record through
[`xynolog-archivist-record`](../archivist-record/README.md), and what changes in
the working tree through
[`xynolog-archivist-staging`](../archivist-staging/README.md).

| Module | What it holds |
|---|---|
| `bus` | The channels it answers, a reply to each request, and every appended event published as a fact |
| `surface` | Its HTTP surface: its health, the event log by position, a resource's files and description, conversations, and the uploads. `accept` is which file a read is given, and `file` its bytes, whole or a range |
| `serve` | The surface's connections: a request that has arrived whole is handled to its end |
| `archivist` | `Archivist`: the record and what stands around it, behind one lock |
| `commands` | What each command is checked for, what it appends, and what its reply carries |
| `browse` | The reads, from the views, the log, the working tree and the knowledge base's engines |
| `content` | The working tree: a resource's content is a file in it, named by a storage URI |
| `representations`, `anchored` | The files of a resource, and the anchored texts among them |
| `conversations` | What is recorded of a conversation |
| `jobs` | A job by the log of its resource, and what its holder may write for it |
| `locks` | Locks taken by name |

What each of them does is in Protocol's
[ARCHIVIST.md](https://github.com/xynolog/protocol/blob/main/contract/ARCHIVIST.md).

## Tests

They keep a knowledge base of their own in a temporary directory, and send its
surface requests in the process.

- Those of what reaches the disk run themselves again under `strace`.
- `make test-no-hard-links` runs those that store a file on a file system that
  has no hard links.
- `surface/tests/held_once` reads from the allocator the most memory that a
  request held, so the tests have the binary's.
