# SnapPaste

[简体中文](README.md) | English

A lightweight clipboard history tool built with Rust + Slint, quick access, fast search, and instant paste.


<p align="left">
  <img src="image.png" width="30%" />
  <img src="image-2.png" width="30%" />
  <img src="image-1.png" width="30%" />
</p>

## Features

- Global hotkey support (default `Alt+Z`)
- Dual-view: History & Favorites, with search support
- Pin, favorite, delete, and clear records
- Favorites import/export (JSON)
- Window appears at the mouse position
- Privacy filtering for password manager clipboard entries
- Light/Dark theme support with automatic system theme sync

## Current Version Notes

- This release focuses on text clipboard functionality. Image recording and image pasting are not yet available.

## Tech Stack

- Rust
- Slint
- SQLite (rusqlite)
- arboard
- windows-sys (native Windows window & input control)
- clipboard-master

