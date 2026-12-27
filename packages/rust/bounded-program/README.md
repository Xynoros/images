# xynolog-bounded-program

One run of a program for one document. A file somebody else made can crash the
program that opens it, or have it run without end. So a service has such a
program run here, once for each question, and what becomes of it is an answer
and nothing else.

**Not published.** It is a crate of this workspace.
[`xynolog-pdfium-reader`](../pdfium-reader/README.md),
[`xynolog-tesseract`](../tesseract/README.md) and
[`xynolog-typst`](../typst/README.md) run their programs through it, and
`scripts/check-dependency-boundaries.sh` holds that no other crate does. It
knows of no document and of no service: what to ask, how an answer is read and
what a bad end means are its caller's.

- **`Program::answer`** answers what the program printed, or `Unanswered`: it
  was not started, it failed, or it was ended for its time or its output.
- **A run is given** a directory of its own, which is removed however the run
  ends, the files and the input its question comes with, and the variables its
  `Program` states. It is told nothing of the service's environment.
- **An input** is bytes, or a file that is open. `unnamed` makes such a file,
  for a document that is asked about more than once.
- **A run is held to** its `Limits`: a time, the memory it may name, and what it
  may print. The memory is each process's own limit, so a run is also marked as
  the first that the system ends where memory runs out.
- **A run waits for its turn.** A service makes as many turns as its memory
  holds runs, and hands the same ones to each of its programs. They are given in
  the order they are asked for, and a run's time begins with its turn.
- **Whatever the program started** is ended with it, however it ended.
- **A caller who stops waiting** ends the run.

`src/limits.rs` and `src/group.rs` are the only unsafe code. The tests have a shell in the place of
the program. `make test-rust` runs them.
