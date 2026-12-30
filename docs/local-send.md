# Quick Send from other programs on the same computer

A helper program (a share menu, a plugin of another app) can ask the OpenPlay
PC app to Quick Send files to an OpenPlay receiver. OpenPlay asks you first,
every time, in its own window.

**Status:** built, off by default. Tested in one process only
(`cargo test -p openplay-local-send -p openplay-app`), never with a real helper
program. Never run on Windows.

The first helper program is in this repository: a plugin for the Windows app
NekoDrop, [`tools/openplay-nekodrop-plugin`](../tools/openplay-nekodrop-plugin/README.md).
It was never run under NekoDrop.

## Using it

1. In the app: **Settings**, "Quick Send from other programs", switch on "Let
   programs on this computer ask to send files".
2. Press **Copy** and give the token to the program you trust. **Show** does
   not work while you share your screen.
3. When the program asks, OpenPlay shows the receiver's name and address, how
   many files, their total size and every name, with **Send** and **Do not
   send**. OpenPlay takes no file bytes before you press Send.
4. The receiver then asks its own user as for any Quick Send: Allow, the code
   (typed in the OpenPlay window), and the questions about files.

**New token** shuts out every program that has the old one, at once. Switching
it off closes the port, drops every program and stops a send that is under way.

If the port is in use, or the file with the token is damaged, it stays off and
the settings page says why. The port is `local_send_port` in `config.toml`
([configuration.md](configuration.md)). It never tries another one.

To try it without a helper program, put the token you copied in the environment
variable `OPENPLAY_LOCAL_SEND_TOKEN`, then:

```sh
cargo run -p openplay-local-send --example send_files                    # lists receivers
cargo run -p openplay-local-send --example send_files -- "Board" a.txt
```

## The question

- Only a click on Send says yes. No key does, no timer, not the status icon,
  and there is no "always".
- Send is locked while another device controls this computer (touch control).
  "Do not send" is not.
- The buttons do nothing for the first 800 ms in a window that has the focus.
  Send also waits until the end of the list was on screen. "Do not send" does
  not wait for that.
- "Do not send" has the keyboard, so Enter says no.
- One send at a time, for all programs together. Others get `busy`.
- After "Do not send" the next question must wait: 5 seconds, then twice as
  long after each refusal, up to an hour. The wait belongs to the token, so a
  new connection does not end it. It is forgotten when you make a new token,
  switch this off, or close OpenPlay. A question that the program takes back
  counts like a refusal if it went within 800 ms, or if it is not the first one
  taken back since you last pressed Send. Otherwise the wait is 5 seconds.
- The question keeps the receiver it was asked with (address and certificate),
  whatever the network announces meanwhile.
- It is not drawn while the receiver page has a question of its own, or a code
  must be typed. The window is not raised: OpenPlay asks the desktop for
  attention, and the status icon shows a line that opens the window.

## Wire protocol, version 1

TCP to 127.0.0.1, port 7295 by default. Every message is one JSON object on one
line ending in `\n`. A program in Rust can use `openplay_local_send::client`.

### Handshake

```text
client  {"hello":1,"nonce":"<Nc>"}
server  {"hello":1,"nonce":"<Ns>","proof":"<receiver proof>"}
client  {"proof":"<sender proof>"}
```

A nonce is 32 random bytes as 64 hex digits, new for each connection. A proof is
`openplay_crypto::pairing::auth_proof(token, side, Ns, Nc, port)`, with the port
in decimal; "Proof" below spells it out. The client must check the server's
proof and hang up if it is wrong, before it sends anything else. A first line
that is not a hello closes the connection with no byte sent back. Each line is
at most 256 bytes, and the whole handshake may take 5 seconds.

**Proof.** The HMAC-SHA256, in lower-case hex, with the token's 64 characters
(ASCII, lower case) as the key. The message is these parts in order, each with
its length in front as 8 bytes, big endian: the text `auth`, the side (`receiver`
or `sender`), `Ns`, `Nc`, the port in decimal.

### Client to server

| Message | Meaning |
|---|---|
| `{"type":"look","on":true}` | Tell me the receivers, and changes. The whole list comes again after each `on`. |
| `{"type":"send","id":1,"peer":"<peer id>","files":[{"name":"a.txt","size":3}]}` | Ask to send. `id` is a whole number from 0 that is higher than every one before on this connection, also after a send that failed. Then wait for `ready`. |
| `{"type":"data","id":1,"file":0,"len":3}` and then exactly `len` raw bytes | Bytes of the file at place `file`. 1 to 262144 at a time, files in order, each with exactly the announced size. An empty file has no `data`. |
| `{"type":"cancel","id":1}` | Take a send back, at any stage. |

### Server to client

| Message | Meaning |
|---|---|
| `{"type":"peer","id":"...","name":"Board"}` | A receiver, or a new name for one. The id is random and only good on this connection. It stays good after `look` off. |
| `{"type":"peer_gone","id":"..."}` | It is gone. |
| `{"type":"ready","id":1}` | The person pressed Send. The bytes may come. |
| `{"type":"send","id":1,"state":"sending","done":0,"total":3}` | How far the receiver has the files. |
| `... "state":"sent"` | The receiver has every file. |
| `... "state":"declined"` | The person at this computer pressed "Do not send". |
| `... "state":"cancelled"` | Cancelled by the client or by the person. Files that were already whole at the receiver stay there. |
| `... "state":"failed","reason":"..."` | See below. |

Every state but `sending` is the end of that send. Reasons: `busy` (another send
is open), `wait` (too soon after a refusal), `no_peer`, `no_files`,
`too_many_files` (over 100), `too_big` (over 2 GiB in all), `bad_name`,
`stalled` (no bytes for 60 seconds), `disk`, `cannot_start` (OpenPlay could not
open a session with that receiver now), and `not_sent` (the session ended
without the files; the OpenPlay window says why, also when the person at the
receiver refused). Treat an unknown reason as a failure too.

A name must be one plain file name: no folder, no slash, no hidden or
direction-changing character, no name Windows reserves, no space or dot at an
end. It is refused, never changed.

### What closes the connection

Anything else than the above: bytes before `ready`, in the wrong order or more
than announced, an `id` that is not higher than the last, a line over 131072 bytes, more than 20 messages
in a second from all programs together (`data` does not count, it is slowed
down), or a client that does not read. At most two programs are connected at a
time, at most five may connect in a second, and four more may be in the
handshake. Closing the connection withdraws the question and stops the send;
ending only the sending half counts as closing.

## Security

What it does:

- Listens on 127.0.0.1 only. The token never crosses the socket. The server
  proves itself first, so a program that sits on the port learns nothing.
  Proofs hold both nonces, the side and the port, so they cannot be replayed,
  sent back, or passed on from another port.
- A web page cannot speak to it: an HTTP request or a TLS hello is not a hello,
  and gets no byte back.
- The client names files and sends bytes. OpenPlay opens no path a client
  names, so links, network paths and "does this file exist" play no part.
- The bytes wait in a private folder with a random name in the local data
  folder. It is deleted when the send is over, for whatever reason. What a
  killed run left is deleted when this is next switched on with the same port,
  or after a day.
- A program is told receivers' names and nothing else about them: no address,
  no certificate, no key. Only receivers found on the network, not those added
  by address, none behind a relay. A failure is a word from the list above.
- The token, proofs and file names are not logged. A line that cannot be read
  is dropped without its text.

What it cannot do:

- **A program that runs as the same user, or an administrator, cannot be kept
  out.** It can read the token file, change the settings or click in the window
  for you. The token keeps out programs in a sandbox, programs of other users,
  and web pages.
- The connection is not encrypted after the handshake. Reading it takes the
  rights above. On Windows OpenPlay asks for the port for itself alone
  (`SO_EXCLUSIVEADDRUSE`), so that no other program can open it too and stand
  between the two. That part was never run on Windows.
- A program with the token learns the names of the receivers near you, for as
  long as it asks.
- It can be kept busy. A program that holds the places for a handshake keeps
  others from connecting, also without the token; one that has the token can
  hold the places for programs, or the one open question. Switching it off, or
  a new token, ends that for those who have the token. Nothing is sent by it.
- The names in the question are chosen by the program. OpenPlay does not look
  at what is in a file. Characters of a name that the font cannot draw are shown
  as boxes, with a line that says so.

The code: `crates/net/openplay-local-send` (endpoint and client),
`crates/apps/openplay-app/src/local_send.rs` and `local_send_question.rs`.
