# crates/ui/openplay-ui/src

Source of the `openplay-ui` crate: the common look of the OpenPlay windows and what every window has around its pages.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate root: the colours, the theme, touch sizes, cards, buttons, the digit pad, badges, stat tiles, clipboard helpers and `Notice`. |
| `shell.rs` | `Shell`: the shortcuts, the settings, help and About pages and the opening animation of one window. |
| `help.rs` | The words of the help page. |
| `about.rs` | The words of the About page, as data: what OpenPlay is, the ways to connect, the features with where each works, the one table of systems, safety and help. Its tests hold the exact feature names and compare the numbers with `packaging/` and `android/`. |
| `problem.rs` | `Problem`: what went wrong and what to do next, with the technical text folded away. |
| `size.rs` | The text size, how the page grows with the window, and the centred column. |
| `remembered.rs` | The small file beside the config with the text size and the page last open. |
| `shortcuts.rs` | Keyboard shortcuts: one table of actions for all windows, with keys the user can change. It has no action for Allow, Accept, "Remember this device" or a code. |
| `link.rs` | Pick Up's widgets for both windows: the box a link is typed into, and the host and whole link that wait for Open. |
| `splash.rs` | The opening animation: the play arrow moves into its place on the app icon. |
| `icon.rs` | The app icon in its colours, drawn with egui shapes for the window and as pixels for the window icon and the tray. |

Status and usage are in the crate's README: [../README.md](../README.md).
