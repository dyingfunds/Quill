<p align="center">
  <img src="assets/icon.svg" width="120" alt="Quill's logo, a white feather on black">
</p>

<h1 align="center">Quill</h1>

<p align="center">A small, fast, black and white terminal with a ninja trail.</p>

<p align="center">
  <img src="docs/demo.gif" width="700" alt="The feather draws itself, flies to the corner and becomes the cursor, which leaves a blade-shaped trail while typing">
</p>

Quill is a black box with a flashing cursor. No tabs, no title bar, no prompt. Right-click to change
nearly everything about it.

## Features

- **Ninja trail.** The cursor glides as you type and leaves a blade-shaped slash behind it.
- **Opening animation.** A feather draws itself and flies off to become the cursor. The shell loads
  behind it, and any key skips it.
- **Settings window.** Right-click anywhere. Changes show up live and save themselves, every setting can
  be searched for, and each has its own reset button.
- **Nothing but a cursor.** Your prompt is hidden in fish and bash without touching your config. You
  can turn it back on.
- **Themes.** Seven to start from, every color can be changed, and a slider turns all program
  output black and white.
- **Pictures.** Shows real ones from programs that send them, using the Kitty graphics protocol or iTerm
  inline images. For a fastfetch logo, set its logo type to `iterm`. With chafa, use `-f kitty`.
- **Remembers its place.** Opens where you last closed it, at the same size.
- **Updates itself.** Checks GitHub for a newer version, and installs it when you say so.
- **Light.** Drawn on the CPU, repainting only what changed. No GPU needed.

<p align="center"><img src="docs/settings.png" width="460" alt="The settings window"></p>

## Installing

Quill runs on Linux with X11. You need [Rust](https://rustup.rs) and fontconfig, which nearly every
desktop already has.

Download this repository and run the installer:

```sh
git clone https://github.com/dyingfunds/Quill.git
cd Quill
./install.sh
```

Then open Quill from your app menu. `./install.sh --uninstall` removes it again.

## Using it

| | |
| --- | --- |
| Right-click, or `Ctrl+,` | Settings |
| `Ctrl+Shift+C`, `Ctrl+Shift+V` | Copy, paste |
| Double-click, triple-click | Select a word, a line |
| Middle-click | Paste the last selection |
| `Ctrl` with `+`, `-`, `0` | Text size |
| Wheel, `Shift+PageUp`, `Shift+PageDown` | Scroll back |
| `F11` | Full screen |
| Drag the top edge | Move the window |
| Drag any other edge | Resize it |
| `quill -e command` | Run something other than your shell |

Settings live in `~/.config/quill/config.toml`, which you can also edit by hand.

## Good to know

- Wayland is not supported directly. It may work through XWayland, though windows may not reopen in the same place.
- Input methods (for typing Chinese, Japanese or Korean) are not supported yet. Displaying them is.
- The prompt is only hidden in fish and bash. Other shells keep theirs.
- Quill collects nothing about you. It goes online for one thing: once a day it asks GitHub for the
  newest version number. Turn that off under Settings, Updates. Updating needs `curl`.

## Releasing a new version

1. Raise `version` in `Cargo.toml`, and for the `quill` entry in `Cargo.lock`. Running `cargo build` does
   the second one for you.
2. Describe what changed in [CHANGELOG.md](CHANGELOG.md).
3. Upload the changes to the `main` branch.

GitHub then tests it, builds it and publishes a release by itself, which takes a few minutes. Everyone's
Quill offers it as an update from there. Uploads that do not change the version only run the tests.

## License

[MIT](LICENSE). Terminal emulation is by
[alacritty_terminal](https://crates.io/crates/alacritty_terminal), which is Apache-2.0.
