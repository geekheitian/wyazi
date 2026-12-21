# wyazi

A yazi-inspired GUI file manager for Windows, written in Rust with `egui`/`eframe`.

## Features (MVP)

- Three-part layout: breadcrumb + file list + preview pane
- Vim-style keyboard navigation
- Async-free but fast directory listing, filtered and sorted (dirs first)
- Preview: syntax-highlighted text, images, binary/large-file fallbacks
- File operations: copy/cut/paste, recycle-bin delete, rename, create file/folder
- Drive switcher, hidden-file toggle, incremental filter
- CJK fonts loaded from Windows (`Deng.ttf`, fallback `simhei.ttf`)

## Keybindings

| Key | Action |
| --- | --- |
| `j` / `k` / arrows | move selection |
| `h` / `Backspace` | parent directory |
| `l` / `Enter` / `o` | open (enter directory / launch file) |
| `g g` / `G` | top / bottom |
| `Ctrl+d` / `Ctrl+u` | half-page down / up |
| `y` / `x` / `p` | yank / cut / paste |
| `d` | delete (recycle bin, with confirmation) |
| `r` | rename |
| `a` / `A` | new file / new folder |
| `.` | toggle hidden files |
| `/` | filter, `Enter`/arrows leave the input, `Esc` to clear |
| `Ctrl+r` | refresh |

Mouse: click to select, double-click to open.

## Build

### Local build

```sh
cargo build
cargo test
```

### Windows GNU cross-compilation from WSL/Linux

The toolchain (mingw-w64) is expected at `~/mingw` (extracted debs, see
`linker.sh`), and `~/.cargo` needs the `x86_64-pc-windows-gnu` target:

```sh
rustup target add x86_64-pc-windows-gnu
PATH="$HOME/mingw/usr/bin:$PATH" cargo build --release --target x86_64-pc-windows-gnu
```

The resulting binary is
`target/x86_64-pc-windows-gnu/release/wyazi.exe`.

To use the `linker.sh` wrapper, copy `.cargo/config.toml.example` to
`.cargo/config.toml` and change the `linker` path to the absolute path of
`linker.sh` on your machine. The checked-in `.cargo/config.toml` contains no
machine-specific paths, so local builds work without extra configuration.

## TODO

- Async directory loading / file watching
- Multi-select and batch operations
- Tabs, bookmarks, trash view
- Archive browsing (zip/tar)
- Themes and config file
