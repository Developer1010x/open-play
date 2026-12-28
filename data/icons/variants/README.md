# data/icons/variants

The app icon in each colour the user can choose. All files draw the same shape; only the colours differ. `crates/ui/openplay-ui/src/icon.rs` compiles them in, and a test there counts the `.svg` files in this folder against its list of colours.

| File | Title inside the SVG |
|---|---|
| `blue.svg` | OpenPlay (Blue) |
| `coral.svg` | OpenPlay (Coral and navy) |
| `indigo.svg` | OpenPlay (Indigo and amber) |
| `lime.svg` | OpenPlay (Deep teal and lime) |
| `sunset.svg` | OpenPlay (Sunset) |
| `teal.svg` | OpenPlay (Teal to blue) |
| `violet.svg` | OpenPlay (Violet and mint) |

The `icon_colour` setting that picks one is described in [`docs/configuration.md`](../../../docs/configuration.md).

See [../../README.md](../../README.md) for the other files in `data/`.
