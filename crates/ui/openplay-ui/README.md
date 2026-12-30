# openplay-ui

Common look of the OpenPlay windows: colours, theme, cards, buttons and the
small number tiles used for live stats, plus what every window has around its
pages (shortcuts, settings, opening animation, the app icon). It builds on egui
and `openplay-common` (to read and save the settings), with no networking and no
media, so sender and receiver stay looking the same.

| Item | Use |
|---|---|
| `apply_touch_sizes` | Finger sized controls, used by the receiver |
| `apply_theme` | Call once when the window is created |
| `card` | A rounded box to group related things |
| `primary_button` | The one main action of a screen |
| `badge` | Small coloured label, for example the protocol name |
| `stat` | A number with its caption |
| `marked_button` | A button with a tick, cross, triangle or square; tick and cross ones cannot be pressed from the keyboard |
| `link_entry`, `show_link` | Pick Up: the box for a link, and a received link with its host and warnings |
| `request_copied_text` | The clipboard's text when "Send clipboard" is pressed: at once on macOS and Windows, by egui's paste on Linux |
| `Shell` | Shortcuts, the Settings page and the opening animation around a window's pages |
| `Action`, `Host` | The one table of shortcut actions, and which program has which |
| `icon` | The app icon in seven colours: drawn with egui shapes, as pixels, and the launcher file |

The colour constants (`BACKGROUND`, `ACCENT`, `SUCCESS` and so on) are also
public. Used by `openplay-sender`, `openplay-receiver` and `openplay-app`.
