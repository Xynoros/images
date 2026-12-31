# xynolog-supervisor

The supervisor of a Xynolog service in its container: one program, run with
the service's command as its arguments. It starts the service, starts it again
when it dies, kills it when it hangs, gives up on it when it refuses to boot,
and passes a stop on to it.

**Not published, and linked by no crate.** Every image carries it at
`/usr/local/bin/supervise`, and `tini` starts it with the image's `CMD`
([`scripts/audit-supervision.sh`](../../../scripts/audit-supervision.sh)). It is
three things there:

- **With `XYNOLOG_SUPERVISE` set**, as the launcher sets it, it is the
  supervisor.
- **With it unset or empty**, it becomes the service, in its own process, so the
  container ends as the service does and whatever runs the container decides what
  follows.
- **With `--probe` and nothing else**, it is the image's `HEALTHCHECK`: it asks
  the service's health once, as the supervisor does, and exits 0 when it is well,
  and 1 when it is not or cannot be asked.

## What it reads, and what it writes

- `SUPERVISE_NAME`, the service's name, and `SUPERVISE_PROBE`, the URL of its
  health, are required of a supervisor: without either, or with either empty, it
  exits 2, as it does when the probe is no `http://` URL it can ask. A health
  check needs the second alone.
- With no command, it exits 1. A command that it cannot become makes it exit 127
  where there is no such program, and 126 where there is.
- Each refusal is said on stderr.
- Its events are one line each, `[supervise <UTC time>] <text>`, printed to
  stdout and appended to `/xynolog-state/<name>-supervisor/events.log`, or to
  `/tmp/<name>-supervisor/events.log` where the first cannot be made. Past
  256 KiB the log keeps the newest half of its lines. Each life is told the
  log's path as `SUPERVISE_EVENTS`, and starts with Protocol's line, written
  by the SDK's `service_telemetry_log_lines_supervisor_line`: a service counts
  those lines to report `xynolog.process.restarts`.
- Each life reads nothing (its stdin is `/dev/null`), and takes every signal
  at its default.

It is started with every variable the service is, keys among them, so before
anything else it hides from every other process of its own user's.

## What follows a death

| How long the life lived | What follows |
|---|---|
| Under 10 s: it refused to boot | It is started again after 2 s. The fifth such death in a row is given up on: the supervisor exits 1. |
| 10 s to under 60 s: it crash-looped | It is said to be crash-looping, and how it died, and it is started again after a wait that doubles from 2 s, to at most 60 s. |
| 60 s or more | Both counts end. It is started again after 2 s. |

How long a life lived is read from a monotonic clock.

## Hangs and stops

- Ten seconds after a life starts, and every ten seconds after that, the
  supervisor asks the probe with an HTTP GET; a 2xx answer within 5 s is a
  success. Once the probe has been answered, three failures in a row make the
  service hung: the supervisor says so, sends it TERM, and KILL 5 s later. A
  service whose probe was never answered is never killed.
- TERM or INT stops the supervisor. During a life it sends the service TERM,
  never INT, and waits for it however long it takes; its stop line carries the
  service's own status, and it exits 0. Between lives it exits 0 at once.

## Tests

`src/policy.rs` holds the policy's unit tests: every rule of what follows a
death, with no clock and no process. `tests/process/` runs the program as an
image runs it, over `sh -c` services that die on cue, with an endpoint that
answers the probe or stops answering.

The process tests run where [`scripts/test-rust.sh`](../../../scripts/test-rust.sh)
runs them, in its Alpine container, as root.
