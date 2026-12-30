# openplay-app/examples

`ui_shots.rs` opens the window with made-up screens and casts, goes through its pages and
saves a PNG picture of each. It uses no network, no status icon and no settings of this
computer.

```bash
cargo run -p openplay-app --example ui_shots -- 480x760 /tmp/shots
```

The first argument is the size of the window in points, the second the folder for the
pictures. A third, `compact`, shows the small controls of the sharing-only program
before its first touch.
