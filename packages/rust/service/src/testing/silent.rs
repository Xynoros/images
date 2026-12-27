//! What a service that starts dials, and waits for: a port that says nothing
//! (`Silent`), and a broker that says no more than its greeting
//! (`SilentBroker`).

use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// How long a service that is getting somewhere is waited for.
const GETS_THERE_WITHIN: Duration = Duration::from_secs(20);

/// A port that is listened on and never answers: whatever dials it is seen
/// to have, and waits.
pub struct Silent(std::net::TcpListener);

impl Silent {
    #[expect(clippy::new_without_default, reason = "it takes a port of the machine")]
    pub fn new() -> Silent {
        let listener =
            std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port is taken");
        listener
            .set_nonblocking(true)
            .expect("it is asked without waiting");
        Silent(listener)
    }

    pub fn port(&self) -> u16 {
        self.0.local_addr().expect("the port taken").port()
    }

    /// Whoever dialled it and is not taken yet.
    pub fn dialled(&self) -> Option<std::net::TcpStream> {
        match self.0.accept() {
            Ok((connection, _)) => Some(connection),
            Err(nobody) if nobody.kind() == ErrorKind::WouldBlock => None,
            Err(failure) => panic!("whether it was dialled is not known: {failure}"),
        }
    }

    /// The first connection to it, once there is one.
    pub async fn once_dialled(&self) -> std::net::TcpStream {
        tokio::time::timeout(GETS_THERE_WITHIN, async {
            loop {
                if let Some(connection) = self.dialled() {
                    return connection;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("it is dialled within the time given")
    }
}

/// A NATS broker that greets whoever dials it and answers its first `PING`,
/// so that it is connected, and answers nothing it is asked after.
pub struct SilentBroker {
    port: u16,
    asked: watch::Receiver<bool>,
    answering: JoinHandle<()>,
}

impl SilentBroker {
    pub async fn new() -> SilentBroker {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("a port is taken");
        let port = listener.local_addr().expect("the port taken").port();
        let (asking, asked) = watch::channel(false);
        let answering = tokio::spawn(async move {
            let (mut connection, _) = listener.accept().await.expect("it is dialled");
            let (read, mut write) = connection.split();
            let mut said = BufReader::new(read).lines();
            // As much of a greeting as a client looks at: with no room for a message, it would send none.
            write
                .write_all(
                    b"INFO {\"max_payload\":1048576,\"headers\":true,\"jetstream\":true}\r\n",
                )
                .await
                .expect("it is greeted");
            while said.next_line().await.expect("it is read").as_deref() != Some("PING") {}
            write.write_all(b"PONG\r\n").await.expect("it is answered");
            while let Ok(Some(_)) = said.next_line().await {
                asking.send_replace(true);
            }
        });
        SilentBroker {
            port,
            asked,
            answering,
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Return once whoever is connected has asked it something.
    pub async fn once_asked(&mut self) {
        tokio::time::timeout(GETS_THERE_WITHIN, self.asked.wait_for(|asked| *asked))
            .await
            .expect("it is asked within the time given")
            .expect("the broker holds the sender");
    }
}

impl Drop for SilentBroker {
    fn drop(&mut self) {
        self.answering.abort();
    }
}
