# explorer-rs

A fast, native re-creation of the Windows 11 File Explorer, written in Rust.

It looks and behaves like the real thing (tabs, breadcrumbs, command bar, Mica, navigation pane, Home, hover tips, all eight views, dark and light theme) and ships as one small `.exe` with nothing to install.

> Unofficial project. Not affiliated with or endorsed by Microsoft.

## Download

Get `explorer-rs.exe` from [Releases](../../releases) and run it. You can pass a folder to open: `explorer-rs.exe C:\Windows`.

The exe is not code-signed, so SmartScreen may warn you the first time. Requires 64-bit Windows 11.

## Why it is fast

- Direct2D on the GPU, drawn only when something changes. An idle window uses no CPU.
- Folders are listed on a background thread straight from the Win32 API, and sorted with precomputed keys that give Explorer's own natural order.
- Only the rows on screen are drawn, and only their icons and thumbnails are loaded.
- Search walks the folder tree on several threads and shows results as they arrive.
- Finished text layouts are cached, so scrolling keeps up with a 120 Hz display.

## Fast copy and move

Copying uses its own engine instead of Explorer's:

- Many files at once on SSDs and network drives, one at a time on hard disks.
- Moving within a drive is an instant rename.
- Files that already exist are collected and asked about once, at the end. Nothing waits for you.
- Progress panel with a speed graph, pause, cancel and undo. Close the window and it finishes in the background.
- Replaced files are swapped in only when the new copy is complete, and a move never deletes an original that was not copied.

| Median of 3 runs | Explorer's engine | robocopy /MT:16 | explorer-rs |
| --- | --- | --- | --- |
| 500 small files (2 to 62 KB) | 2.98 s | 0.91 s | **0.33 s** |
| One 1 GB file | 0.96 s | 1.29 s | **0.63 s** |

Measured on one laptop (NVMe SSD, 12 threads, Defender on), copying within the same drive. "Explorer's engine" is `IFileOperation`, called without its progress window. Large files are limited by the drive, so expect less of a difference there. To repeat it: `cargo test --release bench -- --ignored --nocapture`.

Anything the engine cannot do, such as protected folders or phones, is handed to Windows. Delete, rename and "Show more options" also go through the Windows shell, so the Recycle Bin and shell extensions work as usual.

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+T, Ctrl+W, Ctrl+Tab | New, close, next tab |
| Alt+Left, Alt+Right, Alt+Up | Back, forward, up |
| Ctrl+L, Ctrl+F | Address bar, search |
| Ctrl+Shift+N, F2, Del, Shift+Del | New folder, rename, recycle, delete permanently |
| Ctrl+C, Ctrl+X, Ctrl+V, Ctrl+Shift+C | Copy, cut, paste, copy as path |
| Ctrl+Shift+1 to 8, Ctrl+wheel | Change view |
| Alt+Enter, Alt+P, F5 | Properties, details pane, refresh |
| Shift+F10 | Show more options (classic menu) |

## Not there yet

- Preview pane, Gallery's photo timeline, and the Filter menu on Home
- Undo covers copies, moves and renames, not deletes (use the Recycle Bin)
- "New" offers folders, text documents and bitmaps (the classic menu has the rest)
- Screen reader support

## Build

Needs Rust and the Visual Studio Build Tools (C++ workload).

```
cargo build --release
```

Settings are kept in the registry under `HKCU\Software\ExplorerRs`. Delete that key to reset.
