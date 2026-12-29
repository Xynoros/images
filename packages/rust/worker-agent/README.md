# xynolog-worker-agent

The Worker's agent at each knowledge base: it is listed there, claims the jobs
its engines are for, has each done, and says how it ended.

**Not published.** It is a crate of this workspace, built into the
[Worker](../../../worker/README.md), whose binary signs in, confirms the
knowledge base, and puts the agent to work there with what each engine does its
jobs with: a model's client, or the programs that read files. What is done of a
job is [`xynolog-worker-jobs`](../worker-jobs/README.md)'.
`scripts/check-dependency-boundaries.sh` holds that this crate links no driver.

| Module | What it holds |
|---|---|
| `knowledge_base` | A knowledge base the service serves: how it stands, what the health endpoint says of it, and its work, started again after trouble |
| `agent` | The agent at one, for one life of it: the channels of its stream, and its engines at work until one of them meets trouble or the service stops |
| `engine` | An engine: the worker it is listed as, and its claims, one job at a time |
| `held_job` | One held job, from the claim that handed it over to the end of its attempt |
| `interruptions` | What ends an engine's work from outside it: a stop, a stall, or trouble at the knowledge base |
| `unserved` | Why the work at a knowledge base ended, where it was not told to stop |
| `telemetry` | The span of each job, and the counts of those held |
| `said` | The lines it logs |
| `testing` | With the `testing` feature: what its tests share with the binary's |

What each of them does is in Protocol's
[WORKER-SERVICE.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-SERVICE.md).

## Tests

They run over the SDK's doubles, as
[`xynolog-worker-jobs`](../worker-jobs/README.md)' `testing` gives them: the test
plays the dispatcher, the record and the gateway, and scripts the model.
