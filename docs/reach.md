# Reach: casting across networks

OpenPlay casts over the local network. **Reach** is the same OpenPlay session —
a receiver given by address or ID, Allow, the 6-digit code, the same TLS — reaching a
receiver that is not on your LAN. It is not a cloud service and not a video call.
One cast between two networks has been made, over a VPN; it dropped after about 55
seconds (see [Results](#results)).

There are three ways. R0 and R1 use a VPN and are the recommended ones. R2 (a relay,
so no VPN is needed) is EXPERIMENTAL and has never been tried between two networks.

## R0 — over a VPN, no code needed

Put both machines on **Tailscale** (or Headscale, or any WireGuard VPN). Each
gets a private address, Tailscale's in `100.64.0.0/10`. On the sender press **Not
listed?** and, under **On this network**, type the receiver's VPN address and its port
(7290 by default). The code check runs exactly as on a LAN.

- mDNS discovery does not cross a VPN (no multicast), which is why you add the
  receiver by address rather than picking it from the list.
- WebRTC connects through the host candidate which each side gathers on its VPN
  interface. No STUN server is asked.
- Packet size should not be a problem: the sender makes video packets of at most
  1200 bytes (`mtu` in `sender_pipeline.rs`), and Tailscale's interface takes 1280.
- A firewall on the receiver must let the sender in on the VPN interface. With
  `ufw` on Linux (not tried yet):

  ```bash
  sudo ufw allow in on tailscale0 to any port 7290 proto tcp   # signaling
  sudo ufw allow in on tailscale0 proto udp                    # video, sound, files
  ```

The steps for a run between two networks are in
[two-machine-test.md](two-machine-test.md), "Runbook: Tailscale".

## R1 — the receiver shows its VPN address

So nobody has to run `ip addr`, the receiver's waiting page shows its VPN address
when it has one: *"From another network: add 100.x.y.z, port 7290"*, under **Not listed there?**,
below the ordinary LAN line.

It is detected in `crates/apps/openplay-receiver/src/window/netaddr.rs`:

- An IPv4 in Tailscale's CGNAT range `100.64.0.0/10`, or an IPv6 in Tailscale's
  `fd7a:115c:a1e0::/48`, on any interface — the range itself is the signal; or
- a routable address on an interface named like a VPN (`tailscale*`, `tun*`,
  `wg*`, `utun*`, `zt*`).

Loopback, unspecified and link-local addresses are never shown. The picker is a
pure function with unit tests; the detection uses `if-addrs` (already in the tree
via `mdns-sd`). The LAN line is unchanged; the VPN line is added only when a VPN
address is found.

On the sender, a receiver whose address is in Tailscale's range has a "via VPN"
label in the list. Unit tested; no sight of it with a real VPN receiver is on record.

## R2 — no VPN, through a relay (EXPERIMENTAL)

A small server which you run yourself, `openplay-relay`, connects the two computers
by a short Reach ID. It passes on bytes it cannot read: TLS, Allow and the code run
inside, as on a LAN. There is no built-in relay. **Built and tested inside one
computer only. No cast between two networks has been tried, and nothing on a phone.**

1. Run the relay on a server both sides can reach:
   `openplay-relay --listen 0.0.0.0:8443 --tls-cert cert.pem --tls-key key.pem`.
   See section 19 of [relay-design.md](relay-design.md) for the limits, and for what
   you must ensure behind a reverse proxy.
2. On the receiver's waiting page open **More** and press **Reach (EXPERIMENTAL):
   receive over the internet**. Read the notice, type the relay (`relay.example.org:8443`) and, for
   most home networks, a STUN server (`stun://host:port`). Press **Turn Reach on**.
3. Tell the other person the ID on the screen, by phone for example. It works for one
   cast and for 15 minutes; then a new one shows.
4. On the sender press **Not listed?**, then **On another network**, type the ID, the
   relay and the STUN server, and press **Share once**.
5. On the receiver press **Allow**. The prompt says that the request came through a
   relay. Then type the code from the receiver's screen on the sender. The code is
   needed every time.

On Android the steps are the same: the receiver's button is on the phone app's
waiting page (not on the board build), and the sender's "Reach ID..." is on "Share
screen" (phone build). The STUN server is typed as `stun://host:port` there too.

The relay does not carry video. If the two computers find no direct way to each
other, the cast ends and says so. Use a VPN then (R0). When the connection is lost,
the sender does not reconnect: ask for a new ID.

## Results

A run counts as a success only with a report. A run is added here with its date, both systems,
the way (R0, R1 or R2), and whether Tailscale said "direct" or "via DERP".

| Run | Way | Result |
|---|---|---|
| Mac on a phone hotspot to a Linux laptop at home, 31 December 2026 | R0 (Tailscale) | Connected and showed a picture, then dropped after about 55 seconds. "Direct" or "via DERP" was not noted, and no log is kept here |
| Linux to Linux, two networks (#82) | R0 | No run on record |
| Linux to Mac, two networks (#92) | R0 | No run on record |
| Relay between two networks | R2 | No run on record |
