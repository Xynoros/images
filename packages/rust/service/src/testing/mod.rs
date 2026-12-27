//! What a service's boot tests run it with: the service as a process
//! (`process`), what it reaches before it follows anything, stood in for
//! over real HTTP/1.1 (`stand_in`), and what it dials and is not answered by
//! (`silent`).
//!
//! Behind the `testing` feature, which a service's tests turn on and no
//! binary does.

pub mod process;
pub mod silent;
pub mod stand_in;
