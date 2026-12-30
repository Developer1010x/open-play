//! Who may talk to the endpoint: both ends prove that they have the token,
//! the server first, and the token is never sent.
//!
//! ```text
//! client  {"hello":1,"nonce":Nc}
//! server  {"hello":1,"nonce":Ns,"proof":P(receiver)}
//! client  {"proof":P(sender)}
//! ```
//!
//! `P` is `openplay_crypto::pairing::auth_proof` over the token, the side, both
//! nonces and the port. The nonces are new for each connection, so a proof is
//! good once; the side is in it, so it cannot be sent back to its maker; and
//! the port is in it, so a program on another port cannot pass it on.
//!
//! The server goes first so that a program which took the port gets nothing
//! from a client: neither a proof nor a name. A caller whose first line is not
//! a hello gets no byte at all, so a web page or a port scanner learns nothing.

use openplay_crypto::pairing::{auth_proof, random_hex, verify_auth_proof, Side};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

use crate::line::Lines;
use crate::token::{is_hex_64, Token};

/// Version of the handshake and the messages.
const VERSION: u32 = 1;

/// Longest line of the handshake, without its line feed.
pub(crate) const MAX_HELLO_LINE: usize = 256;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientHello {
    hello: u32,
    nonce: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServerHello {
    hello: u32,
    nonce: String,
    proof: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientProof {
    proof: String,
}

fn proof(token: &Token, side: Side, server: &str, client: &str, port: u16) -> String {
    auth_proof(token.expose(), side, server, client, &port.to_string())
}

fn is_proof(token: &Token, side: Side, server: &str, client: &str, port: u16, proof: &str) -> bool {
    verify_auth_proof(
        token.expose(),
        side,
        server,
        client,
        &port.to_string(),
        proof,
    )
}

/// One message as a line, with its line feed.
pub(crate) fn to_line(message: &impl Serialize) -> Vec<u8> {
    let mut line = serde_json::to_vec(message).expect("plain data always serialises");
    line.push(b'\n');
    line
}

/// The server's half. `true` once the caller has proved that it has the token.
/// Nothing is written unless the first line is a valid hello.
pub(crate) async fn admit<R, W>(
    lines: &mut Lines<R>,
    writer: &mut W,
    token: &Token,
    port: u16,
) -> bool
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let Ok(line) = lines.line(MAX_HELLO_LINE).await else {
        return false;
    };
    let client = match serde_json::from_slice::<ClientHello>(&line) {
        Ok(hello) if hello.hello == VERSION && is_hex_64(&hello.nonce) => hello.nonce,
        _ => return false,
    };
    let server = random_hex();
    let hello = to_line(&ServerHello {
        hello: VERSION,
        proof: proof(token, Side::Receiver, &server, &client, port),
        nonce: server.clone(),
    });
    if writer.write_all(&hello).await.is_err() {
        return false;
    }
    let Ok(line) = lines.line(MAX_HELLO_LINE).await else {
        return false;
    };
    serde_json::from_slice::<ClientProof>(&line)
        .is_ok_and(|answer| is_proof(token, Side::Sender, &server, &client, port, &answer.proof))
}

/// The client's half, without the socket: [`Greeting::hello`] goes out, and
/// [`Greeting::answer`] turns what comes back into the client's proof.
pub(crate) struct Greeting {
    nonce: String,
}

impl Greeting {
    pub(crate) fn new() -> Self {
        Self {
            nonce: random_hex(),
        }
    }

    pub(crate) fn hello(&self) -> Vec<u8> {
        to_line(&ClientHello {
            hello: VERSION,
            nonce: self.nonce.clone(),
        })
    }

    /// `None` if the other end did not prove that it has the token: then
    /// nothing more may be sent to it.
    pub(crate) fn answer(&self, line: &[u8], token: &Token, port: u16) -> Option<Vec<u8>> {
        let server: ServerHello = serde_json::from_slice(line).ok()?;
        let proved = server.hello == VERSION
            && is_hex_64(&server.nonce)
            && is_proof(
                token,
                Side::Receiver,
                &server.nonce,
                &self.nonce,
                port,
                &server.proof,
            );
        proved.then(|| {
            to_line(&ClientProof {
                proof: proof(token, Side::Sender, &server.nonce, &self.nonce, port),
            })
        })
    }
}
