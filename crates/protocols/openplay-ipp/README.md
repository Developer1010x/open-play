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
this` for those). Run it for the test only.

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
