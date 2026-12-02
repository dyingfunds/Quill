# Changelog

What changed in each version of Quill, newest first.

## [0.2.14] - 2026-12-01

### Fixed

- With your own fish prompt, resizing the window left old copies of the prompt all over the screen, or wiped what
  was above it. fish now leaves rearranging the text to Quill, as it does for other terminals.
- Making the window narrower no longer pushes a prompt on the top line out of sight, or moves the output up when
  there is room below.

## [0.2.13] - 2026-12-01

### Fixed

- Resizing a window quickly could crash Quill.

## [0.2.12] - 2026-12-01

### Fixed

- On KDE with X11, dragging a window bigger could still show a white block along the edge. KDE was repeating the
  border over the new area, so the border now moves in by one pixel while a window is being resized.

## [0.2.11] - 2026-12-01

### Fixed

- On X11, the new part of a window being made bigger could be white for a moment. It now has the theme's
  background from the start. The same goes for the settings window.

## [0.2.10] - 2026-12-01

### Changed

- Everything that enters or leaves the screen now starts fast and settles gently: all three opening animations,
  the trail, its sparks, and the flash for the bell.

## [0.2.9] - 2026-12-01

### Added

- Wayland support. Quill uses it by itself on Wayland desktops, and everything works as it does on X11:
  the clipboard, middle-click paste, opacity, the title bar, full screen and the settings window. Screens with
  scaling get sharp text. Wayland does not let programs place their windows, so only the size is remembered.

## [0.2.8] - 2026-12-01

### Added

- Links are underlined when pointed at, and Ctrl+click opens them. Only web, FTP and mail addresses.
- Selecting past the top or bottom edge scrolls.
- Choosing a theme no longer loses your own colors. They are kept as a Custom theme.
- Searching the settings understands everyday words, such as dark, blink, zoom or transparent.
- The settings say when a font is not installed, why something is greyed out, and when a change only shows
  in a new window.

### Fixed

- Double-clicking selects all of an address or of `file.c:12`.
- Ctrl+Backspace deletes a word.
- Choosing a theme while another window had a different one could save a mix of the two.

### Changed

- Updates are now part of the About page.

### Removed

- The Copy, Paste, Select all and Clear buttons, and the button that reset a whole page.
- The setting that wrote Quill's name under the feather in the opening animation.

## [0.2.7] - 2026-12-01

### Removed

- Pictures, to keep Quill small. Programs that send them are ignored.
- Thirteen settings that hardly anyone changes: bright bold text, show bold, show italics, sharper text, letter
  spacing, flash speed, stay solid while typing, programs can change the cursor, programs get right-click,
  starting width and height, keep on top, and the update repository. Quill now always does what it did by
  default, and config files that mention them still work. Copies built from a fork still update from it.

## [0.2.6] - 2026-12-01

### Changed

- Pictures use far less memory. They are freed once they are no longer on screen or in the history, pictures
  that can only be shown once are kept at no more than twice their shown size, and the limit for all of them
  together is 64 MB instead of 160 MB.
- Less work for the processor: scrolling moves what is already drawn, small changes only look at the lines
  that changed, and the trail and the opening animation take about half as much.

## [0.2.5] - 2026-12-01

### Added

- PNG and JPEG pictures sent as iTerm inline images. fastfetch can show one as its logo this way, with
  nothing else installed: `fastfetch --logo-type iterm --logo photo.png --logo-width 34 --logo-height 10`.

## [0.2.4] - 2026-12-01

### Fixed

- Pictures from chafa did not show at all.
- Animations that chafa plays no longer use more and more memory.

## [0.2.3] - 2026-12-01

### Added

- Pictures. Programs that use the Kitty graphics protocol can show them, for example
  `chafa -f kitty photo.png`. They scroll with the text, scale with the font size, and follow the Program
  colors setting. Only pictures sent through the terminal are shown: Quill never opens a file because a
  program asked it to. Animations are not supported.

## [0.2.2] - 2026-11-30

### Changed

- New installs start with a different look: the Mono theme, the FreeMono font (or your system's monospace
  font if it is missing), a thinner pulsing cursor that glides more slowly, a few sparks, a thinner border,
  and a shorter opening with a small feather and no name. Your shell's greeting is shown too. Settings you
  have already saved stay as they are, and the reset buttons now go back to this look.

## [0.2.1] - 2026-11-30

### Security

- Pasting removes hidden control characters, such as Escape and Ctrl+C, in every program. They could act
  as key presses. Before, only Escape, Ctrl+C and one other were removed, and only in programs with
  bracketed paste. Tabs and line breaks are kept.

## [0.2.0] - 2026-11-30

The first public release.

[0.2.14]: https://github.com/dyingfunds/Quill/compare/v0.2.13...v0.2.14
[0.2.13]: https://github.com/dyingfunds/Quill/compare/v0.2.12...v0.2.13
[0.2.12]: https://github.com/dyingfunds/Quill/compare/v0.2.11...v0.2.12
[0.2.11]: https://github.com/dyingfunds/Quill/compare/v0.2.10...v0.2.11
[0.2.10]: https://github.com/dyingfunds/Quill/compare/v0.2.9...v0.2.10
[0.2.9]: https://github.com/dyingfunds/Quill/compare/v0.2.8...v0.2.9
[0.2.8]: https://github.com/dyingfunds/Quill/compare/v0.2.7...v0.2.8
[0.2.7]: https://github.com/dyingfunds/Quill/compare/v0.2.6...v0.2.7
[0.2.6]: https://github.com/dyingfunds/Quill/compare/v0.2.5...v0.2.6
[0.2.5]: https://github.com/dyingfunds/Quill/compare/v0.2.4...v0.2.5
[0.2.4]: https://github.com/dyingfunds/Quill/compare/v0.2.3...v0.2.4
[0.2.3]: https://github.com/dyingfunds/Quill/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/dyingfunds/Quill/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/dyingfunds/Quill/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/dyingfunds/Quill/releases/tag/v0.2.0
