# Reach: casting across networks

OpenPlay casts over the local network. **Reach** is the same OpenPlay session —
discovery or add-by-address, Allow, the 6-digit code, the same TLS — reaching a
receiver that is not on your LAN. It is not a cloud service and not a video call.
Nothing here is confirmed across real networks yet.

The plan has three steps. R0 and R1 work over a VPN today; R2 (a relay, so no VPN
is needed) is planned, in `docs/features-map.md`.

## R0 — over a VPN, no code needed

Put both machines on **Tailscale** (or Headscale, or any WireGuard VPN). Each
gets a private address, Tailscale's in `100.64.0.0/10`. On the sender use **Add
by address** with the receiver's VPN address and the receiver's port (7290 by
default). The code check runs exactly as on a LAN.

- mDNS discovery does not cross a VPN (no multicast), which is why you add the
  receiver by address rather than picking it from the list.
- WebRTC should connect: each side gathers a host candidate on the VPN
  interface. **Unverified.** Watch the MTU — a VPN interface is smaller than
  Ethernet, and large RTP packets can be dropped.

## R1 — the receiver shows its VPN address

So nobody has to run `ip addr`, the receiver's waiting page shows its VPN address
when it has one: *"From another network: add 100.x.y.z, port 7290"*, below the
ordinary LAN line.

It is detected in `crates/apps/openplay-receiver/src/window/netaddr.rs`:

- An IPv4 in Tailscale's CGNAT range `100.64.0.0/10`, or an IPv6 in Tailscale's
  `fd7a:115c:a1e0::/48`, on any interface — the range itself is the signal; or
- a routable address on an interface named like a VPN (`tailscale*`, `tun*`,
  `wg*`, `utun*`, `zt*`).

Loopback, unspecified and link-local addresses are never shown. The picker is a
pure function with unit tests; the detection uses `if-addrs` (already in the tree
via `mdns-sd`). The LAN line is unchanged; the VPN line is added only when a VPN
address is found.

Still to do for R1: the sender could label a receiver that was added by a VPN
address as "via VPN". Not built yet.

## R2 — no VPN (planned)

A small rendezvous server (`tools/openplay-relay`, planned) pairs the two
machines by a short Reach ID and forwards bytes it cannot read; the existing TLS,
Allow and code run unchanged inside that pipe, so the relay cannot read or
impersonate the receiver. STUN finds public addresses; TURN relays media only
when both ends are behind strict NATs. See `docs/features-map.md` for the design
and the cost notes.
