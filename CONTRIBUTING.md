# Contributing

Bug reports and pull requests are welcome.

## Building and testing

```sh
cargo run
cargo test
```

`cargo test` runs in debug mode, which also catches arithmetic overflow. The tests draw into memory,
so they need fontconfig and a monospace font but no display.

## Finding your way around

| File | What it does |
| --- | --- |
| `src/main.rs` | Starts the shell and the window |
| `src/app.rs` | Window, keyboard, mouse, and putting frames together |
| `src/render.rs` | Paints the terminal's text, only where it changed |
| `src/screen.rs`, `src/wayland.rs` | Getting pixels to the window, on X11 and Wayland |
| `src/stretch.rs` | Keeping the border off the edge during a resize |
| `src/clip.rs` | The clipboard |
| `src/link.rs` | Finding and opening links |
| `src/cursor.rs` | The gliding cursor and the ninja trail |
| `src/splash.rs` | The opening animation |
| `src/app/menu.rs` | The settings window |
| `src/panel.rs` | What is inside the settings window |
| `src/place.rs` | Remembering where windows were |
| `src/update.rs` | Updating from GitHub releases |
| `src/settings.rs` | Every setting, the themes and the config file |
| `src/shell.rs`, `shell/` | Choosing the shell and hiding its prompt |
| `src/font.rs`, `src/canvas.rs`, `src/logo.rs` | Fonts, drawing and the feather |

## Adding a setting

Add one line to the list in `src/settings.rs`. The settings window, search, config file, reset buttons and tests
pick it up from there. Then use it wherever it matters with `settings.on(Id::YourSetting)` and friends.

## Keeping things private

Please do not commit screenshots, logs or configs that show your username, folders or keys.
