# xynolog-archivist-record

The Archivist's record: the event log, what is kept of it so that it can be
answered from, and where each file is.

**Not published.** It is a crate of this workspace, built into the
[Archivist](../../../archivist/README.md). It reaches no network and runs no
other program. `scripts/check-dependency-boundaries.sh` holds that it links no
HTTP client or server, no broker's client and no git library.

| Module | What it holds |
|---|---|
| `record` | The record as one thing: an append writes the line and changes the views, and a rebuild makes the views what the log says |
| `log` | The event log: a stream of files for each resource, for the vocabulary, for each principal and for each conversation, a stored event to a line |
| `view` | A resource's view: what the events of its stream add up to |
| `conversation` | A conversation: what the events of its stream add up to |
| `catalog` | Every resource as a list of them tells of it, held in memory |
| `projections` | The knowledge base's entity types and tag schemas, and what its principals are called |
| `index` | Which resource holds the file at a place in the working tree |
| `names` | The names of a place, which may be more than one: a disk may ignore case, and a directory may be a link |
| `anchored_text` | What the Smelter derived from some bytes, filed under their checksum |
| `shard` | The two directory levels a file is kept under, and what stands for a key that can't name a file |
| `ids` | The rule an id is held to wherever it names a file, and how one is made |
| `kb` | What a knowledge base says of itself, in its project file |
| `agents` | An agent, from its DID, and `attribution`: the one place that says who a thing is attributed to |
| `disk` | The flush that puts on the disk what has been written |
| `ahead` | Reading ahead: several files are read at once, and what is in them is used in order, one after the other |
| `traced` | With the `testing` feature: a test run again in a process of its own, where `strace` sees its system calls or fails them |

Events, views and annotations keep their members in the order they were given
in: other processes read the files, and Protocol says each byte of them.

What each of them does is in Protocol's
[ARCHIVIST.md](https://github.com/xynolog/protocol/blob/main/contract/ARCHIVIST.md).

`examples/convert-instruments.rs` is a program run by hand, and in no image:
[archivist/tools](../../../archivist/tools/README.md) says what it is for.
