# xynolog-bounded-program

One run of a program for one document. A file somebody else made can crash the
program that opens it, or have it run without end. So a service has such a
program run here, once for each question, and what becomes of it is an answer
and nothing else.

**Not published.** It is a crate of this workspace.
[`xynolog-pdfium-reader`](../pdfium-reader/README.md),
[`xynolog-tesseract`](../tesseract/README.md) and
[`xynolog-typst`](../typst/README.md) run their programs through it, and
`scripts/check-dependency-boundaries.sh` holds that no other crate does. The
Smelter and the Worker, whose programs they are, hide with it from their own
user. It knows of no document and of no service: what to ask, how an answer is
read and what a bad end means are its caller's.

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
- **Whatever the program started** is ended with it, however it ended, and the
  program is ended with the service, however that ends.
- **A caller who stops waiting** ends the run.

## A program that is locked down

A file somebody else made can take over the program that opens it. `locked_down`
says that a program opens such files, as PDFium's and Tesseract do, and Typst's
does not. It runs as the service's own user, and is kept from the service by four
things, each of which needs the others:

- **What holds a key hides from its own user** (`hide_from_its_user`), so that
  Linux lets no other process of that user's read its variables or its memory. A
  service does it before anything else, and so does its supervisor. What isn't
  ours, `tini`, the shell and `wget`, is a file the user may run and not read
  (`shared/runtime/Dockerfile`). Linux hides a program whose starter may not read
  its file, so the container is started with no capability, which is what
  `--cap-drop ALL` asks for: xynolog's launcher does so on Docker
  (`scripts/launched-with.sh`), and whoever starts the image without it should.
  The machine must not set `fs.suid_dumpable` to 1, a setting for debugging that
  no container can change.
- **The program has no capability**, which would let it read them all the same,
  and what it starts gains none. Where a container gives its processes
  capabilities, as Apple's `container` does, this is what hides those that aren't
  ours: a user with capabilities may read every file, so the file's mode hides
  nothing there, and Linux lets no process without them read one that has them.
- **It has no file open** but its standard three.
- **It may ask the system for what is on a list** (`src/lockdown.rs`), and for
  nothing else: to read files, to compute, and to start threads. So it reaches no
  network, starts no process, and signals, slows or follows none. Anything else
  is answered as a call the system doesn't have. A new release of PDFium,
  Tesseract or the C library may ask for something that is not on it, and then
  does without, or fails the tests that read documents.

What the service's user may read or write among the files, such a program may
too. A process of that user's that doesn't hide is one it can read, and can write
in unless the machine has Yama, as Ubuntu does and Apple's `container` doesn't.
Another run is such a process: it holds no key, but it holds another document,
and its answer. A service that lets one program run at a time has none beside it.

## Its tests

The tests have a shell in the place of the program, and `make test-rust` runs
them. `examples/locked_down.rs` is a program that tries what it is kept from, and
`make test-locked-down` runs it in the Smelter's image, beside a Smelter, on each
machine the image is built for. It sees every process of the container, and may
neither read one nor write in its memory.

`src/limits.rs`, `src/group.rs`, `src/start.rs` and `src/lockdown.rs` are the only
unsafe code.
