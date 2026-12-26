# xynolog-archivist-staging

A working tree's changes, recorded where a person can commit them.

**Not published.** It is a crate of this workspace, built into the
[Archivist](../../../archivist/README.md).

- **`Staging`** is the job, as a trait. `staging_for` answers the driver for a
  knowledge base: the git one where it syncs git, and otherwise one that moves
  its files and runs no program.
- **Git is run in `src/git.rs` alone.** `archivist/scripts/check-staging-boundary.mjs`
  holds that, for all of images' source.
- **A move happens or it fails. Staging is best-effort:** it is done soon after
  a change and not at each one, and one that fails is logged.
- **One driver for each repository.** Git's index has one writer, so every store
  of a repository shares the driver `staging_for` answered.

`tests/contract.rs` holds both drivers to what the trait promises, and the git
one to what it promises beyond that. What the Archivist stages, and when, is in
Protocol's
[ARCHIVIST.md](https://github.com/xynolog/protocol/blob/main/contract/ARCHIVIST.md).
