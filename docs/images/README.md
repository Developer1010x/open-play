# docs/images

Screenshots of the apps, shown in the root `README.md`.

| File | What it shows |
|---|---|
| `share-page.png` | The PC app's "Share my screen" page: the receiver list with "Add by address", the quality options, and the "Share computer sound", "Sound only" and "Second Screen" boxes. |
| `receive-page.png` | The PC app's "Receive" page with the "Start receiving" button. |
| `receiver-allow-prompt.png` | The receiver's "Allow this device to cast?" prompt: the sender's name with its warning, the "Remember this device" box, and the Allow and Deny buttons. |
| `receiver-waiting.png` | The receiver's waiting page: its name, "Ready", the three steps for the other device, the Fullscreen button, and the closed "Not listed there?" and "More" sections. |

The two receiver pictures are drawn with made-up data:

```bash
cargo run -p openplay-receiver --features probe --example ui_shots -- 800 600 FOLDER waiting consent
```

See [../README.md](../README.md) for the documentation index.
