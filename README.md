# wyazi

A yazi-inspired GUI file manager for Windows, written in Rust with `egui`/`eframe`.

![no screenshot yet]()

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
| `d` | delete (recycle bin) |
| `r` | rename |
| `a` / `A` | new file / new folder |
| `.` | toggle hidden files |
| `/` | filter, `Esc` to clear |
| `Ctrl+r` | refresh |

Mouse: click to select, double-click to open.

## Build

The project cross-compiles from WSL/Linux to a Windows GNU target. The toolchain
(mingw-w64) is expected at `~/mingw` (extracted debs, see `linker.sh`), and
`~/.cargo` needs the `x86_64-pc-windows-gnu` target:

```sh
rustup target add x86_64-pc-windows-gnu
PATH="$HOME/mingw/usr/bin:$PATH" cargo build --release --target x86_64-pc-windows-gnu
```

The resulting binary is
`target/x86_64-pc-windows-gnu/release/wyazi.exe`.

`.cargo/config.toml` points rustc at `linker.sh`, which injects the mingw
include/lib search paths.

## TODO

- Async directory loading / file watching
- Multi-select and batch operations
- Tabs, bookmarks, trash view
- Archive browsing (zip/tar)
- Themes and config file
