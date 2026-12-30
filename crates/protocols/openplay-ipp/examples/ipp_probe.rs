//! A probe to run by hand with a real iPhone, iPad or Mac: it announces a
//! printer, prints what the device asks, and saves what the device prints.
//!
//! `cargo run -p openplay-ipp --example ipp_probe -- <port> <folder>`
//!
//! It prints each request line, each header name, the IPP operation and each
//! attribute name (with the value when it is a number, a keyword, a MIME type
//! or a URI; never a name or a text, never a byte of the document), and
//! whether the Print Inbox's strict rules would have let the request in. It
//! is a measuring tool, not the Print Inbox: it asks nobody, it saves every
//! job anyone on the network sends while it runs, and it goes on where the
//! Print Inbox would refuse. It prints that warning when it starts, serves
//! 8 connections at once and saves 20 documents unless told another number.
//! Run it for the test and stop it with Ctrl-C.

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use openplay_ipp::advertise::Advertiser;
use openplay_ipp::attr::{op, status, tag, Attr, Message};
use openplay_ipp::http::{Body, Conn, HttpError, RawHead};
use openplay_ipp::printer::{requested, Printer, JPEG, PATH, PDF};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

const USAGE: &str =
    "usage: ipp_probe <port> <folder> [--name NAME] [--format MIME]... [--txt KEY=VALUE]...
                 [--max-jobs N] [--loopback]
  <port>     the TCP port to listen on (try 8631; 631 needs root)
  <folder>   an existing folder; each job is saved in it as a new file
  --name     the printer name the device lists (default: OpenPlay probe)
  --format   a MIME type to offer; repeat it. Default: application/pdf and image/jpeg
  --txt      a further mDNS TXT pair, for example --txt URF=none
  --max-jobs how many documents are saved before every further one is turned
             away (default: 20, at most 1000)
  --loopback listen on 127.0.0.1 only and announce nothing: for a test with a
             client on this computer";

/// Most connections served at once; a further one is closed at once.
const MAX_CONNECTIONS: usize = 8;
const DEFAULT_MAX_JOBS: u32 = 20;
const MOST_MAX_JOBS: u32 = 1000;

const WARNING: &str = "
  ########################################################################
  #  WARNING: this probe is not the Print Inbox. It asks nobody.         #
  #  While it runs, ANY device on this network can print to it, and      #
  #  every document is SAVED to the folder below without a question.     #
  #  Run it for the test only, and stop it with Ctrl-C when done.        #
  ########################################################################
";

struct Args {
    port: u16,
    folder: PathBuf,
    name: String,
    formats: Vec<String>,
    txt: Vec<(String, String)>,
    max_jobs: u32,
    loopback: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = std::env::args().skip(1);
    let port = args.next().ok_or("no port")?;
    let port: u16 = port.parse().map_err(|_| format!("not a port: {port}"))?;
    if port == 0 {
        return Err("the port must not be 0".into());
    }
    let folder = PathBuf::from(args.next().ok_or("no folder")?);
    if !folder.is_dir() {
        return Err(format!("not an existing folder: {}", folder.display()));
    }
    let mut parsed = Args {
        port,
        folder,
        name: "OpenPlay probe".into(),
        formats: Vec::new(),
        txt: Vec::new(),
        max_jobs: DEFAULT_MAX_JOBS,
        loopback: false,
    };
    while let Some(flag) = args.next() {
        if flag == "--loopback" {
            parsed.loopback = true;
            continue;
        }
        let value = args.next().ok_or(format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--name" => parsed.name = value,
            "--format" => parsed.formats.push(value),
            "--max-jobs" => {
                parsed.max_jobs = value
                    .parse()
                    .ok()
                    .filter(|n| (1..=MOST_MAX_JOBS).contains(n))
                    .ok_or(format!("--max-jobs must be 1 to {MOST_MAX_JOBS}"))?;
            }
            "--txt" => {
                let (key, value) = value.split_once('=').ok_or("--txt needs KEY=VALUE")?;
                parsed.txt.push((key.to_string(), value.to_string()));
            }
            _ => return Err(format!("unknown option: {flag}")),
        }
    }
    if parsed.formats.is_empty() {
        parsed.formats = vec![PDF.to_string(), JPEG.to_string()];
    }
    Ok(parsed)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(why) => {
            eprintln!("{why}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let formats: Vec<&str> = args.formats.iter().map(String::as_str).collect();
    let printer = match Printer::new(&args.name, rand::random(), args.port, &formats) {
        Ok(printer) => Arc::new(printer),
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let listener = if args.loopback {
        TcpListener::bind((Ipv4Addr::LOCALHOST, args.port)).await
    } else {
        // Both address families where the system allows it, else IPv4 only.
        match TcpListener::bind((IpAddr::V6(Ipv6Addr::UNSPECIFIED), args.port)).await {
            Ok(listener) => Ok(listener),
            Err(_) => TcpListener::bind((Ipv4Addr::UNSPECIFIED, args.port)).await,
        }
    };
    let listener = match listener {
        Ok(listener) => listener,
        Err(why) => {
            eprintln!("cannot listen on port {}: {why}", args.port);
            return ExitCode::FAILURE;
        }
    };
    let advertiser = if args.loopback {
        println!("--loopback: only this computer can connect, and nothing is announced");
        None
    } else {
        println!("{WARNING}");
        match Advertiser::start(&printer, &args.txt) {
            Ok(advertiser) => Some(advertiser),
            Err(why) => {
                eprintln!("cannot announce the printer: {why}");
                return ExitCode::FAILURE;
            }
        }
    };
    if !args.loopback {
        println!(
            "printer \"{}\" announced as _ipp._tcp with subtype _universal",
            printer.name()
        );
        for (key, value) in printer
            .txt()
            .iter()
            .map(|(k, v)| (*k, v))
            .chain(args.txt.iter().map(|(k, v)| (k.as_str(), v)))
        {
            println!("  TXT {key}={value}");
        }
    }
    println!(
        "host {} port {} path {PATH}",
        printer.host(),
        printer.port()
    );
    println!(
        "up to {} documents are saved in {}, then every further one is turned away. \
         Stop with Ctrl-C.",
        args.max_jobs,
        args.folder.display()
    );

    let probe = Arc::new(Probe {
        printer,
        folder: args.folder,
        numbers: AtomicU32::new(0),
        saved: AtomicU32::new(0),
        max_jobs: args.max_jobs,
    });
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let stop = stop_signal();
    tokio::pin!(stop);
    loop {
        let accepted = tokio::select! {
            () = &mut stop => break,
            accepted = listener.accept() => accepted,
        };
        let (stream, peer) = match accepted {
            Ok(accepted) => accepted,
            Err(why) => {
                eprintln!("accept: {why}");
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                continue;
            }
        };
        let Ok(place) = connections.clone().try_acquire_owned() else {
            println!("\n[{peer}] closed at once: {MAX_CONNECTIONS} connections are open already");
            continue;
        };
        let probe = probe.clone();
        tokio::spawn(async move {
            let _place = place;
            println!("\n[{peer}] connected");
            match serve(stream, peer, &probe).await {
                Ok(()) | Err(HttpError::Closed) => println!("[{peer}] closed"),
                Err(why) => println!("[{peer}] ended: {why}"),
            }
        });
    }
    // Not left to the end of the process: a program that is killed says no
    // goodbye, and other computers then keep the printer in their lists (a
    // Linux computer keeps a print queue for it) for more than an hour.
    println!("\nstopping");
    if advertiser.is_some() {
        drop(advertiser);
        println!("the printer is taken down: the network was told it is gone");
    }
    ExitCode::SUCCESS
}

/// Ends on Ctrl-C and, on Unix, on a plain `kill`.
async fn stop_signal() {
    let interrupt = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    _ = interrupt => {}
                    _ = terminate.recv() => {}
                }
            }
            Err(_) => {
                let _ = interrupt.await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = interrupt.await;
    }
}

/// What every connection shares.
struct Probe {
    printer: Arc<Printer>,
    folder: PathBuf,
    /// The last job number given out.
    numbers: AtomicU32,
    /// How many documents were saved.
    saved: AtomicU32,
    max_jobs: u32,
}

async fn serve(stream: TcpStream, peer: SocketAddr, probe: &Probe) -> Result<(), HttpError> {
    let printer = &probe.printer;
    let mut conn = Conn::new(stream);
    loop {
        let head = conn.read_head().await?;
        let raw = match RawHead::parse(&head) {
            Ok(raw) => raw,
            Err(why) => {
                println!("[{peer}] not a request head this crate reads: {why}");
                return conn.respond(why.status(), None, true).await;
            }
        };
        println!(
            "[{peer}] {} {} HTTP/1.{}",
            raw.method, raw.path, raw.minor_version
        );
        for (name, _) in &raw.headers {
            println!("[{peer}]   header {name}");
        }
        match raw.check(&printer.host(), PATH) {
            Ok(_) => println!("[{peer}]   strict rules: pass"),
            Err(why) => {
                println!("[{peer}]   strict rules: the Print Inbox would refuse this ({why})")
            }
        }
        let framing = match raw.framing() {
            Ok(framing) => framing,
            Err(why) => {
                println!("[{peer}]   no body can be read: {why}");
                return conn.respond(why.status(), None, true).await;
            }
        };
        println!("[{peer}]   body: {framing:?}");
        let expects = |(name, value): &(String, Vec<u8>)| {
            name.eq_ignore_ascii_case("expect") && value.eq_ignore_ascii_case(b"100-continue")
        };
        if raw.headers.iter().any(expects) {
            conn.send_continue().await?;
        }
        let mut body = Body::new(framing);
        let (request, first) = conn.read_ipp(&mut body).await?;
        describe(peer, &request);

        let mut response = Message::new(request.version, status::OK, request.request_id);
        match request.code {
            op::GET_PRINTER_ATTRIBUTES => {
                response.group(
                    tag::PRINTER,
                    requested(&request, printer.attributes(true, 1)),
                );
            }
            op::PRINT_JOB | op::SEND_DOCUMENT => {
                let n = probe.numbers.fetch_add(1, Ordering::Relaxed) + 1;
                // One more place among the saved documents, or none.
                let place =
                    probe
                        .saved
                        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |saved| {
                            (saved < probe.max_jobs).then_some(saved + 1)
                        });
                if place.is_err() {
                    println!(
                        "[{peer}]   document NOT saved: {} were saved already (--max-jobs)",
                        probe.max_jobs
                    );
                    response.code = status::NOT_ACCEPTING_JOBS;
                } else {
                    match save(&mut conn, &mut body, first, &probe.folder, n).await? {
                        Some((path, size, kind)) => {
                            println!(
                                "[{peer}]   document: {size} bytes, {kind}, saved as {}",
                                path.display()
                            );
                        }
                        None => println!("[{peer}]   document: none"),
                    }
                    // 9: completed.
                    let id = request.op_i32("job-id").unwrap_or(n as i32);
                    response.group(
                        tag::JOB,
                        printer.job_attributes(id, 9, "job-completed-successfully"),
                    );
                }
            }
            op::CREATE_JOB => {
                let n = probe.numbers.fetch_add(1, Ordering::Relaxed) + 1;
                // 3: pending, until the document comes.
                response.group(
                    tag::JOB,
                    printer.job_attributes(n as i32, 3, "job-incoming"),
                );
            }
            op::GET_JOB_ATTRIBUTES => {
                let id = request.op_i32("job-id").unwrap_or(1);
                response.group(
                    tag::JOB,
                    printer.job_attributes(id, 9, "job-completed-successfully"),
                );
            }
            op::VALIDATE_JOB | op::CANCEL_JOB | op::GET_JOBS => {}
            _ => response.code = status::OPERATION_NOT_SUPPORTED,
        }
        // Whatever of the body was not used.
        let mut unused = 0;
        let mut step = [0u8; 8192];
        loop {
            let n = conn.read_body(&mut body, &mut step).await?;
            if n == 0 {
                break;
            }
            unused += n;
        }
        if unused > 0 {
            println!("[{peer}]   {unused} bytes after the attributes were not used");
        }
        println!("[{peer}]   answered with status 0x{:04x}", response.code);
        conn.respond(200, Some(&response.encode()), false).await?;
    }
}

fn describe(peer: SocketAddr, request: &Message) {
    let name = op::name(request.code).unwrap_or("an operation this crate has no name for");
    println!(
        "[{peer}]   IPP {}.{} operation 0x{:04x} ({name}) request {}",
        request.version[0], request.version[1], request.code, request.request_id
    );
    for group in &request.groups {
        let group_name = match group.tag {
            tag::OPERATION => "operation",
            tag::JOB => "job",
            tag::PRINTER => "printer",
            _ => "other",
        };
        println!("[{peer}]   group 0x{:02x} ({group_name})", group.tag);
        for Attr { name, values } in &group.attrs {
            // `{:?}` of a value shows no name and no text: see `attr.rs`.
            let shown: Vec<String> = values.iter().map(|v| format!("{v:?}")).collect();
            println!("[{peer}]     {name} = {}", shown.join(", "));
        }
    }
}

/// Writes the document to a new file. The kind is told from its first bytes;
/// the raster signatures are from memory.
async fn save<S>(
    conn: &mut Conn<S>,
    body: &mut Body,
    first: Vec<u8>,
    folder: &Path,
    n: u32,
) -> Result<Option<(PathBuf, u64, &'static str)>, HttpError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut start = first;
    let mut step = [0u8; 8192];
    while start.len() < 8 {
        let read = conn.read_body(body, &mut step).await?;
        if read == 0 {
            break;
        }
        start.extend_from_slice(&step[..read]);
    }
    if start.is_empty() {
        return Ok(None);
    }
    let (kind, extension) = if start.starts_with(b"%PDF-") {
        ("PDF", "pdf")
    } else if start.starts_with(&[0xff, 0xd8, 0xff]) {
        ("JPEG", "jpg")
    } else if start.starts_with(b"UNIRAST") {
        ("Apple raster", "urf")
    } else if start.starts_with(b"RaS2") {
        ("PWG raster", "pwg")
    } else {
        ("a format this probe does not know", "bin")
    };
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let path = folder.join(format!("job-{seconds}-{n}.{extension}"));
    // A new file or nothing: the probe never writes over a file.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(&start)?;
    let mut size = start.len() as u64;
    loop {
        let read = conn.read_body(body, &mut step).await?;
        if read == 0 {
            break;
        }
        file.write_all(&step[..read])?;
        size += read as u64;
    }
    file.sync_all()?;
    Ok(Some((path, size, kind)))
}
