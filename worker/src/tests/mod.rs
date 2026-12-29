//! What the binary settles of its document and its environment, and one life of
//! its agent. What a started Worker says, and the order it starts in, are
//! `tests/boot.rs`'s.

mod config;
mod life;

use std::process::Command;
use std::sync::Once;

/// The crypto provider a client's requests are made with, which the binary
/// installs as it starts.
pub(super) fn able_to_ask() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        rustls::crypto::ring::default_provider()
            .install_default()
            .expect("none is installed");
    });
}

/// A key of `algorithm`, made for one test.
pub(super) fn made(algorithm: &[&str]) -> String {
    let made = Command::new("openssl")
        .args(["genpkey", "-quiet", "-algorithm"])
        .args(algorithm)
        .output()
        .expect("openssl runs");
    assert!(made.status.success(), "{made:?}");
    String::from_utf8(made.stdout).expect("a PEM is ASCII")
}
