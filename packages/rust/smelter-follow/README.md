# xynolog-smelter-follow

What the Smelter does as it follows the record: it keeps the vector index and
the anchored-text store in step with it, and repairs what either lost.

**Not published.** It is a crate of this workspace, built into the
[Smelter](../../../smelter/README.md), whose binary hands it the drivers its
configuration names. `scripts/check-dependency-boundaries.sh` holds that this
crate links no driver, no PDF reader's or OCR engine's library, and no vendor's
crate.

| Module | What it holds |
|---|---|
| `smelter` | The Smelter, from its start to its close: the events it takes, the work a start plans, and the rebuild it answers |
| `applied` | The logs it follows, and which of their events it applies |
| `reconcile` | The work a start plans: what the index and the store hold, held to what the catalog says they should |
| `index_stamp` | What made an index: the embedding model, and how a text was cut |
| `anchored` | The anchored-text store, which the Archivist keeps |
| `record` | What it reads of the record beside its events: the catalog, a resource's description and its annotations |
| `failed` | Why it could not do what was asked of it |
| `said` | The lines it logs, and the words of its refusals |

What each of them does is in Protocol's
[SMELTER.md](https://github.com/xynolog/protocol/blob/main/contract/SMELTER.md).

## Tests

They run a real Smelter on a transport the test scripts, with its index, its
embedding provider and its bytes in the process (`tests/rig`).

- `reconcile_cases`, `applied` and `messages` hold it to Protocol's tables of
  those names.
- `smelter` holds each rule to a knowledge base somebody thought to write.
  `properties` holds what is to be so of every history, over histories proptest
  makes.
