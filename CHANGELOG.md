# Changelog

What changed in each version of Quill, newest first.

## [0.2.1] - 2026-11-30

### Security

- Pasting removes hidden control characters, such as Escape and Ctrl+C, in every program. They could act
  as key presses. Before, only Escape, Ctrl+C and one other were removed, and only in programs with
  bracketed paste. Tabs and line breaks are kept.

## [0.2.0] - 2026-11-30

The first public release.

[0.2.1]: https://github.com/dyingfunds/Quill/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/dyingfunds/Quill/releases/tag/v0.2.0
