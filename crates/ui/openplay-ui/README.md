# openplay-ui

Common look of the two OpenPlay windows: colours, theme, cards, buttons and the
small number tiles used for live stats. Only egui, no networking and no media,
so sender and receiver stay looking the same.

| Item | Use |
|---|---|
| `apply_touch_sizes` | Finger sized controls, used by the receiver |
| `apply_theme` | Call once when the window is created |
| `card` | A rounded box to group related things |
| `primary_button` | The one main action of a screen |
| `badge` | Small coloured label, for example the protocol name |
| `stat` | A number with its caption |

The colour constants (`BACKGROUND`, `ACCENT`, `SUCCESS` and so on) are also
public. Used by `openplay-sender` and `openplay-receiver`.
