# Windows redraw scheduling

This directory contains the source and normalized manifest from gpui-pre-windows 0.3.12 (Zed revision d2a4fb6). The package is licensed under Apache-2.0. See LICENSE-APACHE. The original crates.io checksum is 7201762420222d5b5ce5bdf0056996199212a3349bfb2457a3a0238c688681f3.

Phoenix Live changes the VSync loop in src/platform.rs. The upstream loop invalidated every window even when it discarded the frame signal for a minimized window. We skip both the signal and the redraw for hidden or minimized windows, while preserving redraws for every visible window. When no window is visible, the loop sleeps for 50 ms outside the window list lock. The engine has a separate capture and encoding clock.

When upgrading, recheck this patch against upstream and test restoring the last minimized window both with and without an active stream.
