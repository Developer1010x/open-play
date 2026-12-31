# openplay-ipp

Print Inbox: OpenPlay poses as a driverless IPP printer on the local network,
so that the Print menu of an iPhone, iPad or Mac can send it a photo or a
document.

**Never tried with an iPhone or an iPad.** What an Apple device needs before
it lists a printer (the `_universal` subtype, the TXT keys, the printer
attributes, the formats) is written from memory and was not checked online.
It may be that an iPhone lists no printer that does not offer Apple raster
(`image/urf`), which this crate does not offer. **The connection is not
encrypted**: it is plain HTTP on the local network, and anyone on that network
can see what is printed.

| Name | What it holds |
|---|---|
| `Cargo.toml` | The manifest. No GStreamer; builds on Linux, macOS and Windows. |
| `src/` | [The library](src/README.md). |
| `examples/` | [The probe](examples/README.md) to run with a real device. |
| `tests/` | [The loopback test](tests/README.md): the whole Print Inbox against a small client, in one process. |

## What it does

`PrintInbox::start` listens on a port, announces `_ipp._tcp` with the
`_universal` subtype, and answers eight IPP operations: Print-Job,
Validate-Job, Create-Job, Send-Document, Cancel-Job, Get-Job-Attributes,
Get-Jobs and Get-Printer-Attributes. Anything else is
`server-error-operation-not-supported`.

A job is written to a private spool folder. Then the caller sees the state
`State::Asked` with the sender's address, the kind (PDF or JPEG), the size
and the file name, and nothing more happens until the caller answers with
`accept` or `refuse` for that job. **Nothing in the crate accepts a job and no
timer does**: a job nobody answers waits, and every other job is told
`server-error-busy`. Only `accept` writes into the folder where files are
saved, with Quick Send's rules: a sanitised name, a new file, never over
another one (`Scan.pdf`, then `Scan (1).pdf`). A job name that is not a safe
file name becomes `Printed 2026-12-30.pdf` (the date is UTC). `refuse` deletes
the job and turns jobs from the same address away for 10 seconds, doubling to
2 minutes when it happens again.

The name reaches the caller in one way: `Question::name_line()`, which gives
`Name chosen by the sender: Holiday.pdf` as one piece of text. `{:?}` of a
question, a state or an IPP message shows no job name, no user name and no
other text a sender wrote.

The state is one value that is replaced, not a queue of events: however many
jobs are thrown at the printer, the caller has one thing to show. A sender
that cancels a job a person was already asked about gets the same cooldown as
a refused one, and no job is taken in the 5 seconds after a question was
raised, whichever address it comes from. So a person is asked at most once
in 5 seconds, and far less often by one address.

While a job is on its way the state is `State::Receiving` with the sender's
address, and `State::Free` when the place is free again, so the caller can
show that the printer is taken and by whom. A job that is given up (a
document that is not PDF or JPEG, a connection that went away, a document not
complete in 5 minutes, a Create-Job with no document after 30 seconds) gives
its sender the same cooldown as a refusal. What is left: one device that
sends a real document slowly can hold the one place for up to 5 minutes, then
waits out a cooldown of at most 2 minutes, and can do it again.

Not wired into the receiver or the app yet: no OpenPlay program starts a
`PrintInbox`. The caller has to keep it off until a person turns it on.

## What other computers do with it

While the printer is announced, every computer on the network sees it, not
only iPhones. **A Linux computer that runs `cups-browsed` adds it as a print
queue by itself**, and a Mac asks it for its attributes. On 30 December 2026
the probe was stopped by killing it, so nothing told the network that the
printer was gone: a Linux laptop kept, and made again, a print queue for it
for more than 40 minutes (the announcement's records live 75 minutes).

So stopping must say goodbye. Dropping a `PrintInbox` (or its `Advertiser`)
unregisters the service and waits until the goodbye has been sent, and the
probe does the same on Ctrl-C and on `kill`. A program that is killed with
`kill -9`, that crashes, or whose computer loses power says nothing, and the
printer stays in other computers' lists until its records run out.

## Limits

- PDF and JPEG only, told from the first bytes; the document is never opened
  or parsed. No Apple raster (`image/urf`), no PWG raster.
- One job received or asked at a time. 16 connections, 4 from one sender.
- "One sender", for the connection limit and the cooldown, is an IPv4
  address or the /64 network of an IPv6 address (with the interface, for a
  link-local one): a device picks the rest of an IPv6 address as it likes.
- Request head 8 KiB, IPP attributes 64 KiB and 256 values, body 64 MiB,
  10 s for a head, 30 s for the IPP attributes, 30 s without a byte,
  5 minutes for a whole document (64 MiB at 2 Mbit/s takes 4 minutes 28
  seconds; a slower sender with a document that large is cut off), 30 s
  between Create-Job and the start of its document.
- Refused before any IPP is read: every method but POST, every Content-Type
  but `application/ipp`, a request with `Origin`, `Referer`, `Cookie` or a
  `Sec-Fetch-*` header, a `Host` that is neither an IP address nor the
  printer's own `.local` name, both Content-Length and Transfer-Encoding, a
  second Content-Length, any transfer coding but `chunked`, folded headers,
  a line end that is not CR LF.
- Anyone on the local network can send a job, and the question shows only
  what the sender says: an address and a name it chose.
- The iPhone sends what it would print (a PDF or a picture of the pages), not
  the original file.
- The spool folder is owner-only on Linux and macOS. On Windows it has the
  permissions of the place the caller chose for it.
- A saved file is owner-only (0600) on Linux and macOS, like a Quick Send file.
- A file is closed before it is deleted or given its name, because Windows
  may refuse either on a file that is open. That has never run on Windows,
  and there is no test for it.
- Saving uses a hard link, as Quick Send does, so a Downloads folder on a disk
  with no hard links (FAT, exFAT) cannot be saved to: `accept` fails and the
  job is gone.
- The IPP numbers (tags, operations, status codes) are from memory of RFC 8010
  and RFC 8011.

## The probe: one run with an iPhone

This run decides the rest of the work, so it comes first. The computer and the
iPhone must be on the same Wi-Fi network.

```sh
mkdir -p ~/ipp-probe
cargo run -p openplay-ipp --example ipp_probe -- 8631 ~/ipp-probe 2>&1 | tee ~/ipp-probe/probe.log
```

1. Wait for the line `printer "OpenPlay probe" announced`.
2. On the iPhone open a photo, then Share, Print, and tap "Printer". Note
   whether "OpenPlay probe" is listed.
3. If it is, choose it and tap Print. Do the same once from Files with a PDF
   and once from Safari with a web page.
4. Stop the probe with Ctrl-C.
5. Keep `~/ipp-probe/probe.log` and the names and sizes of the files in
   `~/ipp-probe`. The log holds request lines, header names, IPP operations
   and attribute names; it holds no document bytes, no job name and no user
   name. It does hold the iPhone's address on the local network.

If the printer is not listed, run it again offering Apple raster, to learn
whether that is what the iPhone looks for (the probe saves a raster job as it
came; nothing in this crate can read one):

```sh
cargo run -p openplay-ipp --example ipp_probe -- 8631 ~/ipp-probe \
  --format application/pdf --format image/jpeg --format image/urf \
  --txt URF=W8,SRGB24,CP1,RS300 2>&1 | tee ~/ipp-probe/probe-urf.log
```

The value of `URF` there is from memory too.

The probe is not the Print Inbox. While it runs, it saves every job that any
device on the network sends it, without asking, and it answers requests the
Print Inbox refuses (it prints `strict rules: the Print Inbox would refuse
this` for those). It says so in a box of `#` when it starts. Run it for the
test only. It serves 8 connections at once and saves 20 documents, then turns
every further one away (`--max-jobs N` for another number, 1000 at most).

To try the probe against a client on the same computer, with nothing
announced and nothing reachable from the network, add `--loopback`:

```sh
cargo run -p openplay-ipp --example ipp_probe -- 8631 ~/ipp-probe --loopback
ipptool -t -f some.pdf ipp://127.0.0.1:8631/ipp/print print-job.test
```

## What was run

On one Mac, 30 December 2026, with the probe on port 8631 and the `ipptool`
that macOS ships (CUPS):

- `ipptool -t -f document-a4.pdf ipp://127.0.0.1:8631/ipp/print print-job.test`
  passed (Print-Job, chunked body), and so did `create-job.test` with a JPEG
  (Create-Job, then Send-Document). Both saved files had the SHA-256 of what
  `ipptool` sent.
- `get-printer-attributes.test` decoded the whole answer and failed on three
  attributes it expects and this printer does not send: `media-col-default`,
  `printer-location`, `printer-more-info`.
- `dns-sd -B _ipp._tcp,_universal` listed the printer.
- Within seconds another device on the same network connected by the
  printer's `.local` name and sent Get-Printer-Attributes twice (asking for
  `all` and `media-col-database`); both requests passed the strict rules.
  Which device it was is unknown. It printed nothing.

That is a test with CUPS on the same computer. It says nothing about an iPhone.

After a security audit on 30 December 2026 (nothing could be saved without
`accept`; the findings were ways to flood a person with questions or to keep
the one place taken), the probe's limits and its stop on Ctrl-C and `kill`
were tried with `--loopback` only. That the goodbye reaches other computers
when the probe is stopped has **not** been tried on a real network with
`_ipp._tcp`; two tests with a browser in the same process show it for the
advertiser, under a service type that is not a printer
(`cargo test -p openplay-ipp --lib advertise -- --ignored`).

The probe was tested that way, not `PrintInbox`: the server with the question
has only run against the client in `tests/loopback.rs`, in one process. Built
and tested on macOS only; not built on Linux or Windows.
