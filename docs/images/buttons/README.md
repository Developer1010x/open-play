# docs/images/buttons

The buttons at the top of the root `README.md`. Each is one small SVG drawn for OpenPlay: no outside font, picture or script, and no company's logo.

| File | Leads to |
|---|---|
| `download-linux.svg`, `download-macos.svg`, `download-windows.svg`, `download-android.svg`, `download-all.svg` | The page of the latest release |
| `user-guide.svg` | `docs/user-guide.md` |
| `install-help.svg` | `docs/install.md` |
| `report-a-problem.svg` | The "new issue" page |
| `contribute.svg` | `docs/contributing.md` |

One style for all, readable on a light and on a dark page:

- Download buttons are 56 high with the fill `#3a46c0`; the others are 44 high with `#2a2f55`. All have a `#8d97f0` border, white text and one `#ffc146` accent in the icon.
- The icon is on a 28 by 28 grid, with lines 2.5 thick.
- The text uses the reader's own system font, so its width differs: leave about 14 free on the right.
- To change a text, change it in the `<text>`, `<title>` and `aria-label`, and in the `alt` of the root `README.md`.

Check the files with `xmllint --noout docs/images/buttons/*.svg`.

See [../README.md](../README.md) for the other pictures.
