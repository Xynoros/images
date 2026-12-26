# xynolog-weaver-follow

What the Weaver does as it follows the record: it applies each event to the
graph, and repairs what the graph lost.

**Not published.** It is a crate of this workspace, built into the
[Weaver](../../../weaver/README.md), whose binary hands it the store its
configuration names. It writes through [`xynolog-graph`](../graph/README.md)'s
traits. `scripts/check-dependency-boundaries.sh` holds that it links no driver
and no graph server's client, and its `clippy.toml` that it reads no clock:
every date in the graph is one an event carried.

| Module | What it holds |
|---|---|
| `weaver` | The Weaver, from its start to its close: the events it takes, the reconcile after its first sweep, and the rebuild it answers |
| `folded` | The logs it follows, and which of their events its fold applies |
| `fold` | What each event asks of the graph. It reads no store and writes none |
| `apply` | One event applied: what the fold asks to see is read from the store, and what it answers is written there |
| `reconcile` | Whether the graph holds what it is to hold of a resource, or of a conversation |
| `said` | The lines it logs |

What each of them does is in Protocol's
[WEAVER.md](https://github.com/xynolog/protocol/blob/main/contract/WEAVER.md).

## Tests

They run over [`xynolog-graph-drivers`](../graph-drivers/README.md)' store in
memory.

- `fold_cases`, `folded` and `messages` hold it to Protocol's tables of those
  names.
- `census` reads the crate's own source: no line of it reads who sent an event,
  or opens a file.
- `properties` holds what is to be so of every history, over histories proptest
  makes.
