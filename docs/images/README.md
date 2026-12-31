# docs/images

Screenshots of the apps, shown in the root `README.md`.

| File | What it shows |
|---|---|
| `share-page.png` | The PC app's "Share" page with made-up screens: the list with one chosen, "Not listed?", the closed "More options", and the button "Share to Living room". Made with `ui_shots` (see `crates/apps/openplay-app/examples`). |
| `receive-page.png` | The PC app's "Receive" page with the "Start receiving" button. Made with `ui_shots` too. |
| `receiver-allow-prompt.png` | The receiver's "Allow this device to cast?" prompt: the sender's name with its warning, the "Remember this device" box, and the Allow and Deny buttons. |
| `receiver-waiting.png` | The receiver's waiting page: its name, "Ready", the three steps for the other device, the Fullscreen button, and the closed "Not listed there?" and "More" sections. |

The download and link buttons of the root `README.md` are in [`buttons/`](buttons/README.md).

The two receiver pictures are drawn with made-up data:

```bash
cargo run -p openplay-receiver --features probe --example ui_shots -- 800 600 FOLDER waiting consent
```

See [../README.md](../README.md) for the documentation index.
