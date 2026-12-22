# `slint-global-menu` 

A cross-platform global menu library for [Slint](https://slint.dev) applications. Define your application's menu **once in Rust** and export it natively to the desktop's top menu bar on **Cutefish (2026 Wayland)**, **KDE Plasma (Wayland)**, and **macOS** — while providing a clean, UI-agnostic data callback (`on_fallback`) so your app can render its own fallback menu on **GNOME**, **X11**, or **Windows**.

---

## 1. Supported Platforms & Crate Structure

| Desktop / OS | Native Protocol / API | D-Bus Required | Keyboard Shortcuts |
| :--- | :--- | :--- | :--- |
| **Cutefish (2026)** | `cutefish_main_menu_manager_v1` (Wayland) | No | Displayed in top bar; app handles key presses. |
| **KDE Plasma (Wayland)** | `org_kde_kwin_appmenu_manager` + `com.canonical.dbusmenu` | Yes (Session Bus) | Displayed in top bar; app handles key presses. |
| **macOS** | `muda` (`NSMenu` / `[NSApp setMainMenu:]`) | No | Handled natively by macOS (`Ctrl` maps to `Cmd`). |
| **GNOME / X11 / Windows** | Inactive (`on_fallback(true, menus)`) | No | Handled by your app's custom fallback UI + `FocusScope`. |

The crate structure organizes core logic, OS-specific backends for Wayland, D-Bus, and macOS, alongside protocol definitions.

---

## 2. Installation & Quick Start

### System Dependencies & Cargo Setup

Linux builds require `libwayland-client` (via `wayland-client`) installed through your distribution's package manager (`pacman`, `apt`, or `dnf`). Add the crate to your `Cargo.toml` via Git or a local path:

```toml
[dependencies]
slint = "1.9"
slint-global-menu = { git = "https://codeberg.org/you/slint-global-menu", branch = "main" }