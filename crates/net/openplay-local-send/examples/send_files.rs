//! Sends files through a running OpenPlay app, as a helper program would. For
//! trying the endpoint by hand.
//!
//! In the app: Settings, "Quick Send from other programs", switch it on, Copy.
//! The token goes in the environment and never on the command line, which
//! other programs can read:
//!
//! ```sh
//! export OPENPLAY_LOCAL_SEND_TOKEN=<SET-VIA-ENV>
//! cargo run -p openplay-local-send --example send_files                  # list receivers
//! cargo run -p openplay-local-send --example send_files -- "Board" a.txt b.jpg
//! ```
//!
//! `OPENPLAY_LOCAL_SEND_PORT` sets another port than 7295.

use std::error::Error;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use openplay_local_send::{
    client, FileItem, SendState, ServerMessage, Token, DEFAULT_LOCAL_SEND_PORT, MAX_DATA_BYTES,
};

/// The number of the one send this program makes.
const SEND: u64 = 1;

/// How long receivers are listed when none is named.
const LIST_TIME: Duration = Duration::from_secs(5);

fn main() -> Result<(), Box<dyn Error>> {
    let token = std::env::var("OPENPLAY_LOCAL_SEND_TOKEN")
        .map_err(|_| "set OPENPLAY_LOCAL_SEND_TOKEN to the token copied from the app")?;
    let token = Token::parse(&token).ok_or("OPENPLAY_LOCAL_SEND_TOKEN is not a token")?;
    let port = match std::env::var("OPENPLAY_LOCAL_SEND_PORT") {
        Ok(port) => port.parse()?,
        Err(_) => DEFAULT_LOCAL_SEND_PORT,
    };
    let mut args = std::env::args().skip(1);
    let wanted = args.next();
    let paths: Vec<PathBuf> = args.map(PathBuf::from).collect();

    let (writer, mut reader) = client::connect(port, &token)?;
    println!("Connected. Looking for receivers...");
    writer.look(true)?;
    if wanted.is_none() {
        std::thread::spawn(move || {
            std::thread::sleep(LIST_TIME);
            writer.disconnect();
        });
        while let Some(message) = reader.next()? {
            if let ServerMessage::Peer { name, .. } = message {
                println!("{name}");
            }
        }
        return Ok(());
    }

    let files = paths.iter().map(|p| item(p)).collect::<Result<_, _>>()?;
    let mut files: Option<Vec<FileItem>> = Some(files);
    while let Some(message) = reader.next()? {
        match message {
            ServerMessage::Peer { id, name } if Some(&name) == wanted.as_ref() => {
                if let Some(files) = files.take() {
                    writer.send(SEND, &id, files)?;
                    println!("Asked. Now answer in the OpenPlay window.");
                }
            }
            ServerMessage::Ready { id } => {
                println!("Allowed. Handing the files over...");
                for (place, path) in paths.iter().enumerate() {
                    let mut file = File::open(path)?;
                    let mut part = vec![0; MAX_DATA_BYTES];
                    loop {
                        let read = file.read(&mut part)?;
                        if read == 0 {
                            break;
                        }
                        writer.data(id, place, &part[..read])?;
                    }
                }
            }
            ServerMessage::Send {
                state,
                done,
                total,
                reason,
                ..
            } => match (state, reason) {
                (SendState::Sending, _) => println!("Sending: {done} of {total} bytes"),
                (SendState::Sent, _) => {
                    println!("Sent.");
                    return Ok(());
                }
                (state, Some(reason)) => return Err(format!("{state:?}: {reason:?}").into()),
                (state, None) => return Err(format!("{state:?}").into()),
            },
            _ => {}
        }
    }
    Err("OpenPlay closed the connection".into())
}

/// The name and the size of a file, which is all that is said about it.
fn item(path: &Path) -> Result<FileItem, Box<dyn Error>> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err("only files can be sent, no folders".into());
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("a file name that is not text")?;
    Ok(FileItem {
        name: name.to_string(),
        size: meta.len(),
    })
}
