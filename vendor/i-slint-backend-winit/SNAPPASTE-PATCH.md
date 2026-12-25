# SnapPaste Windows software-renderer patch

Source: crates.io i-slint-backend-winit 1.17.1. Original source and LICENSES retained.
renderer/sw.rs: Windows draws use NewBuffer rather than trusting
softbuffer buffer age. This renders and presents the full client area on requested
frames, including after hide/show, movement, and hover/caret updates. Other platforms
keep upstream partial rendering. No periodic refresh loop is added.

Tradeoff: more pixels per frame for the small clipboard window, in exchange for
correct transparent-window contents. Reassess against upstream when updating Slint.

Windows software windows disable winit DWM glass at creation and enable
WS_EX_LAYERED before surface creation. The patched softbuffer submits full
premultiplied frames with UpdateLayeredWindow; no visibility-clipped GDI blit.

winitwindowadapter.rs: Windows visibility changes cloak undecorated layered windows
across winit's set_visible(true), strip WS_CAPTION/WS_BORDER/WS_SYSMENU/WS_EX_WINDOWEDGE
while restoring WS_POPUP + WS_EX_LAYERED | WS_EX_TOOLWINDOW, and draw synchronously
before uncloaking so winit's style rewrite never flashes a classic basic-theme frame.

renderer/sw.rs also attaches a hidden WS_EX_TOOLWINDOW owner window and sets
with_skip_taskbar(true) for undecorated Windows popups so winit never sets
WindowFlags::ON_TASKBAR / WS_EX_APPWINDOW or flashes a taskbar icon on show.
