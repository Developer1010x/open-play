# openplay-app

The PC app, binary `openplay`. It has two pages in one window:

- **Share** — the sender (`openplay-sender` library): cast to up to 5 receivers.
- **Receive** — the receiver (`openplay-receiver` library): show up to 5 senders.

Receiving is off till you press **Start receiving**, so a computer is not visible
to the network just because the app is open.

Smart boards and TVs use the `openplay-receiver` binary, which only receives.

```bash
cargo run -p openplay-app
```
