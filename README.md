# wyazi

A yazi-inspired GUI file manager for Windows and macOS, written in Rust with `egui`/`eframe`.

## Features

- Layout: breadcrumb + file list + preview pane, with a toggleable three-pane
  Miller columns mode (parent directory | current directory | preview) that
  falls back to two panes on narrow windows
- Tabs: create, close, reopen, and switch between independent tabs (`t`,
  `Ctrl/Cmd+t`, `Ctrl/Cmd+w`, `Ctrl/Cmd+Shift+t`, `gt`/`gT`, `Ctrl/Cmd+1..9`)
- Bookmarks and directory history quick jump (`b`/`B`/`z`), with fuzzy search
  over recent directories ranked by frecency
- `wyazi.toml` configuration (key remapping, font size, hidden files,
  three-pane default) and built-in dark/light themes with a top-bar toggle
- Vim-style keyboard navigation
- Async directory loading with debounced filesystem watching (auto-refresh)
- Preview: syntax-highlighted text (UTF-8, GBK/GB18030, and UTF-16 with BOM),
  directory child list preview with hidden-file awareness, EXIF-oriented image
  previews downsampled in the background, binary/large-file fallbacks
- Markdown preview: rendered view (headings, inline styles, lists/task lists,
  quotes, code blocks, tables) with instant `m` toggle to raw source, including
  UTF-8/GBK/UTF-16 Markdown files and Markdown inside archives
- SVG vector preview (pure-Rust `resvg`), plus HEIC/HEIF image and MP4/MOV/M4V
  video preview with container metadata (resolution, duration, codec) and
  native OS thumbnails where available (graceful metadata-only fallback);
  SVG previews also work inside archives
- Selectable preview text: drag-select and `Ctrl/Cmd+c` copies selected text
  from code, Markdown, DOCX, PPTX, and XLSX previews without overwriting the
  file clipboard, plus a one-click copy button in the preview header
- External drag-and-drop in: drop files or folders from Finder/Explorer onto
  the window to asynchronously copy them into the current directory (never
  overwrites, read-only guard inside archives, preserves the yank buffer)
- Native cross-app drag-out: drag a single file/folder or the whole marked
  multi-selection out of the file list into browsers, chat apps, IDEs, and
  Finder/Explorer; always copies (never moves) the originals, and stays
  read-only inside archives
- Async directory and multi-selection size calculation (`i`, `du` style):
  background walk with live progress in the status bar, cancel button, and
  symlink-cycle protection
- Lightweight pure-Rust Office preview: `.docx` headings/paragraphs/tables,
  `.xlsx`/`.xls`/`.ods` sheet tabs with a bounded tabular grid, and `.pptx`
  slides with ordered text extraction; also works for Office files inside
  `.zip`/`.tar` archives
- PDF first-page and paginated preview rendered asynchronously in pure Rust
  (`hayro`), with page-aware LRU caching, `[`/`]` page flipping, page count
  display, system CJK font fallback, and PDF previews inside archives
- File operations: copy/cut/paste, recycle-bin delete, rename, create file/folder
  - Multi-select (`Space`, `v` range select, `Ctrl/Cmd+a` toggle-all) for batch
    copy, move, and recycle-bin delete
  - System file clipboard interop: copy files with `y` / `Ctrl/Cmd+c` and paste
    into Finder/Explorer or other apps; paste external files with `p` / `Ctrl/Cmd+v`
  - Lightweight undo (`u`) for rename and single/batch move (up to 20 steps,
    with destination safety checks)
  - Archive VFS: preview, read-only browse (`l`), and safe async extraction (`e`)
    for `.zip`, `.tar`, `.tar.gz`, and `.tgz` (Zip Slip/symlink/bomb guards)
  - Background file operation worker with status-bar progress and cancel
- Developer bridge: copy full path/name to clipboard, open a terminal in the
  current or selected directory, reveal items in Finder/Explorer
- Built-in right-click context menu covering common actions
- Drive/volume switcher, hidden-file toggle, incremental filter
- Smooth edge scrolling and collapsible breadcrumbs for deep paths
- CJK fonts loaded from system fonts on Windows, macOS, and Linux

## Finding files and commands

Use `/` to filter the current directory. Press `s` to search local descendants
by filename. Plain text matches characters in order, ignoring case (e.g.
`rpt` matches `Report.txt`). Use `*.rs`, `file?.txt` or `[ab]*` for glob matching.
Queries are limited to 1,024 UTF-8 bytes. Search skips hidden subtrees unless enabled and does not descend through
directory symlinks. Results arrive in traversal order, capped at 10,000.
Stop keeps partial results. Esc cancels and returns to the original view.
Use the arrows to see a size or text summary (first 4 KiB), Enter to open
or Shift+Enter to select the item in its parent directory.

Press `F6` to choose natural name, size, modification time or extension with
the arrow keys. Toggle descending with `d` and mixed files/folders with `f`.
Enter reloads and sorts the current tab in the background, retaining the selected path.

The command palette accepts Chinese labels, English action names and key
bindings. Use arrows and Enter to execute. The help view is read-only.
Remap these tools in `[keys]` using `search`, `sort`, `commands` and `help`.

## Keybindings

| Key | Action |
| --- | --- |
| `s` | recursive filename search |
| `F6` | sort this tab |
| `Ctrl/Cmd+Shift+P` | command palette |
| `?` | searchable shortcut help |
| `j` / `k` / arrows | move selection |
| `h` / `Backspace` / `←` | parent directory. At a Windows drive root, open the drive picker. Type a drive letter or use ↑/↓, then Enter. Esc cancels. |
| `l` / `Enter` / `o` | open (enter directory / launch file) |
| `g g` / `G` | top / bottom |
| `Ctrl+d` / `Ctrl+u` | half-page down / up |
| `Space` | toggle mark and move down |
| `v` | toggle range selection from the anchor |
| `Ctrl/Cmd+a` | select all visible / deselect all |
| `y` / `x` / `p` | yank / cut / paste (marked items, else current) |
| `Ctrl/Cmd+c` / `Ctrl/Cmd+x` / `Ctrl/Cmd+v` | copy / cut / paste (interoperates with the system file clipboard on copy/paste) |
| `u` | undo last rename or move |
| `e` | extract archive (whole archive in local view, or selected/marked entries inside an archive) |
| `d` | delete to recycle bin with confirmation (supports batch) |
| `r` | rename |
| `a` / `A` | new file / new folder |
| `c` / `C` | copy full path / file name |
| `T` | open terminal in current directory |
| `E` | reveal selection in Finder / Explorer / system file manager |
| `.` | toggle hidden files |
| `\` | toggle 2-pane / 3-pane Miller columns |
| `/` | filter, `Enter`/arrows leave the input, `Esc` to clear |
| `Esc` | clear marks/range selection first, then filter/status |
| `Ctrl+r` | refresh |
| `t` / `Ctrl/Cmd+t` | new tab |
| `Ctrl/Cmd+w` | close current tab |
| `Ctrl/Cmd+Shift+t` | reopen closed tab |
| `g t` / `g T` | next / previous tab |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | next / previous tab |
| `Ctrl/Cmd+1..9` | switch to tab 1..9 |
| `b` / `B` | open bookmarks / toggle bookmark for current directory |
| `z` | directory history quick jump |
| `m` | toggle Markdown rendered / source preview |
| `i` | calculate total size of selected / marked items (`du`) |
| `[` / `]` | previous / next page in PDF preview |

Mouse: click to select, double-click to open, right-click for the built-in
context menu, drag a row to drag files/folders out to other applications
(marked items drag together in list order).

## Configuration

`wyazi` reads an optional `wyazi.toml` at startup:

```toml
theme = "dark"        # "dark" or "light"
font_size = 14.0      # clamped to 10.0..=24.0
show_hidden = false
three_pane = false

[keys]
new_tab = "t"
close_tab = "Ctrl+w"
reopen_tab = "Ctrl+Shift+t"
next_tab = "Ctrl+Tab"
prev_tab = "Ctrl+Shift+Tab"
toggle_three_pane = "\\"
open_history = "z"
open_bookmarks = "b"
toggle_bookmark = "B"
yank = "y"
cut = "x"
paste = "p"
undo = "u"
extract_archive = "e"
toggle_markdown_source = "m"
calc_size = "i"
prev_preview_page = "["
next_preview_page = "]"
```

Key values support single keys such as `j`, `G`, `Space`, `\` and modifier
combinations such as `Ctrl+r`, `Ctrl+Shift+t`, and `Alt+b` (`Ctrl` also maps
to `Cmd` on macOS). Invalid key entries are ignored with a status-bar warning;
a TOML syntax error falls back to the default configuration.

Configuration file locations:

- macOS: `~/Library/Application Support/wyazi/wyazi.toml`
- Windows: `%APPDATA%\wyazi\wyazi.toml`
- Linux: `$XDG_CONFIG_HOME/wyazi/wyazi.toml` (or `~/.config/wyazi/wyazi.toml`)

Bookmarks and directory history are stored alongside it in `bookmarks.toml`
and `history.toml`.

## Build

### Local build

```sh
cargo build
cargo test
```

If WGPU cannot present frames on a virtual X11 desktop, try
`cargo run --locked --features glow` to use OpenGL.
Run `cargo test --locked search_large_tree -- --ignored --nocapture`
to exercise traversal, result limits and cancellation on 100,000 temporary files.

### macOS packaging

On macOS, build the release binary and package `wyazi.app`, a `.zip`, and a `.dmg`
into `dist/`:

```sh
./scripts/package-macos.sh
```

Optional environment variables:

- `VERSION`: release version (defaults to the `version` in `Cargo.toml`)
- `TARGET`: Rust target such as `aarch64-apple-darwin` or `x86_64-apple-darwin`
- `OUT_DIR`: output directory (defaults to `dist`)

The `.app` is ad-hoc signed. It is not notarized, so macOS Gatekeeper may block the
first launch. After copying `wyazi.app` to `/Applications`, clear the quarantine flag:

```sh
xattr -cr /Applications/wyazi.app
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

### Releases

Pushing a tag matching `v*` (for example `git tag v0.1.0 && git push origin v0.1.0`)
triggers the GitHub Actions release workflow, which builds macOS and Windows
packages, generates `SHA256SUMS.txt`, and publishes a GitHub Release.

## TODO

- v0.4.0 core items complete (external drop-in, expanded previews, native
  cross-app drag-out)
