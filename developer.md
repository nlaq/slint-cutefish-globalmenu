# `slint-global-menu` Developer Documentation

A cross-platform global menu library for Slint applications. Define your application's menu once in Rust and export it natively to the desktop's top menu bar on Cutefish (Wayland), KDE Plasma (Wayland), and macOS — while providing a clean fallback callback so your app can render its own in-window menu on GNOME, X11, Windows, or any KDE session where the global menu is disabled.

---

## 1. Mental model

There are three things to understand before writing code:

1. **You define one `Menu` value.** It is pure data — top-level titles, action items with string IDs, separators, submenus, shortcuts, and checkmarks. It contains no widgets and no platform code.

2. **You `attach` it to a `slint::Window`.** `GlobalMenu::attach` inspects the window's platform (Wayland, macOS, or other) and tries to install a native menu bar. It returns a `GlobalMenu` handle that must stay alive for as long as the menu should exist.

3. **You handle clicks with an activation callback.** Every action item carries a string ID (`"file.open"`, `"edit.copy"`, …). When the user clicks it — whether in the native menu bar or in your own fallback UI — your callback receives that ID.

The library never draws UI itself. It either hands your menu to the desktop's native menu bar, or it hands you a `FlatMenu` so you can draw a fallback menu in Slint.

---

## 2. Quick start

    use slint::ComponentHandle;
    use slint_global_menu::{GlobalMenu, Item, Menu};

    slint::include_modules!();

    fn main() -> Result<(), slint::PlatformError> {
        let ui = MainWindow::new()?;

        let menu = Menu::new()
            .menu("&File", [
                Item::new("file.open", "&Open…").shortcut("Ctrl+O"),
                Item::separator(),
                Item::new("file.quit", "&Quit").shortcut("Ctrl+Q"),
            ])
            .menu("&Edit", [
                Item::new("edit.copy", "&Copy").shortcut("Ctrl+C"),
                Item::new("edit.wrap", "&Wrap").checked(true),
            ]);

        // 1. Show the window FIRST so the Wayland surface has its xdg_toplevel role.
        ui.show()?;

        // 2. Attach the menu. Keep the returned handle alive.
        let ui_weak = ui.as_weak();
        let _global_menu = GlobalMenu::attach(ui.window(), menu, move |id| {
            let Some(_ui) = ui_weak.upgrade() else { return };
            match id {
                "file.quit" => { let _ = slint::quit_event_loop(); }
                other => println!("action: {other}"),
            }
        });

        slint::run_event_loop()
    }

**Rules that will bite you if ignored:**

- Call `ui.show()?` **before** `GlobalMenu::attach(...)`. On Wayland the window does not have a `wl_surface` / `xdg_toplevel` until it is shown; attaching earlier yields `Failure::NotReady` and the library retries for ~5 seconds before giving up.
- **Bind the return value.** `let _ = GlobalMenu::attach(...)` drops the handle immediately and tears the menu down. Use `let _global_menu = ...` or store it in your app struct.
- Do **not** declare a Slint `MenuBar` in your `.slint` file if you want the native menu bar. The two would fight for the top bar on desktops that show one.

---

## 3. Getting the global (native) menu

The native path is the default: call `GlobalMenu::attach`, show the window, and the menu appears in the desktop's top bar. Which native API is used depends on the platform:

| Platform | Native API | What appears |
|---|---|---|
| Cutefish (Wayland) | `cutefish_main_menu_manager_v1` | Top bar menu, with shortcuts and check states |
| KDE Plasma (Wayland) | `org_kde_kwin_appmenu_manager` + `com.canonical.dbusmenu` | Top bar menu via KWin + D-Bus |
| macOS | `muda` (`NSMenu` / `[NSApp setMainMenu:]`) | Native macOS menu bar |
| GNOME / X11 / Windows | none | Library reports unavailable; use the fallback (section 4) |

### Checking whether the native menu is active

`is_active()` returns `true` once a native backend has been installed, `false` while pending or after a fallback has been decided.

    let gm = GlobalMenu::attach(ui.window(), menu, on_activate);

    if gm.is_active() {
        println!("native global menu is installed");
    }

If you attach before the window is fully shown, the status starts as `Pending`. Register a one-shot callback instead of polling:

    gm.on_attached(|active| {
        if active {
            println!("native menu bar installed");
        } else {
            println!("no native menu bar — using fallback");
        }
    });

`on_attached` fires exactly once, when the status first resolves to active or unavailable.

### Live updates

`set_menu` replaces the whole menu and pushes the change to whichever backend is active (native or fallback). Wrap the handle in `Rc` if you need to call it from multiple places.

    use std::rc::Rc;

    let gm = Rc::new(GlobalMenu::attach(ui.window(), menu, on_activate));

    // later, e.g. after the user toggles "wrap"
    let gm2 = gm.clone();
    let ui_weak = ui.as_weak();
    ui.on_toggle_wrap(move || {
        let Some(ui) = ui_weak.upgrade() else { return };
        let new_menu = build_menu(/* wrap = */ true);
        gm2.set_menu(new_menu);
    });

On Cutefish and macOS the menu is rebuilt in place; on KDE the `com.canonical.dbusmenu` tree is updated and a `LayoutUpdated` signal is emitted so the panel refreshes. On fallback desktops your `on_fallback` callback is re-invoked with the new `FlatMenu` list.

### Shortcuts and mnemonics

- **Mnemonics:** write `&` before the letter (`"&Open"`). On D-Bus it becomes `_Open` (the dbusmenu convention); on Cutefish/macOS it is stripped and shown as a platform-native mnemonic.
- **Shortcut text:** `"Ctrl+Shift+S"`, `"Alt+F4"`, `"Del"`, `"F5"`, `"PageUp"`. The library translates these to each backend's key-code vocabulary. On macOS, `Ctrl` is mapped to `Cmd` (the comment in `macos.rs` is deliberate — `"Ctrl+O"` becomes Cmd+O, not Ctrl+O).
- **The library does not install global hotkeys.** The shortcut is *displayed* in the menu bar, but your app is still responsible for handling the actual key press (e.g. in a Slint `FocusScope` or your platform's input loop). This is intentional: global hotkey registration is platform-specific and out of scope.

---

## 4. Getting the fallback menu

On desktops without a native global menu — GNOME, most X11 sessions, Windows, and **KDE Plasma sessions where the global menu applet is not installed or is disabled** — the library cannot install a menu bar. In that case it hands your app a plain-data description of the menu so you can draw it yourself.

### Registering the fallback

    use slint_global_menu::{FlatMenu, GlobalMenu};

    let gm = GlobalMenu::attach(ui.window(), menu, on_activate);

    let ui_weak = ui.as_weak();
    gm.on_fallback(move |show, menus: &[FlatMenu]| {
        let Some(ui) = ui_weak.upgrade() else { return };
        if show {
            // Convert `menus` into your Slint model and show your in-window menu bar.
            ui.set_fallback_visible(true);
            ui.set_fallback_menus(convert_to_slint_model(menus));
        } else {
            ui.set_fallback_visible(false);
        }
    });

`on_fallback` fires once the status resolves, and again every time `set_menu` is called. The `show` flag is `true` when the fallback should be visible and `false` when a native menu bar took over (so you can hide a previously shown fallback).

### What `FlatMenu` contains

`Menu::flatten()` produces `Vec<FlatMenu>`, one per top-level menu:

    pub struct FlatMenu {
        pub title: String,          // "File"
        pub items: Vec<FlatItem>,   // flattened children
    }

    pub struct FlatItem {
        pub id: String,             // "file.open", or "" for separators
        pub label: String,          // "Open" — mnemonics stripped
        pub shortcut: String,       // "Ctrl+O" — raw text, not parsed
        pub enabled: bool,
        pub is_separator: bool,
        pub checked: i32,           // -1 = not checkable, 0 = unchecked, 1 = checked
        pub children: Vec<FlatItem>,// always empty in the current flattening
    }

Note that `flatten()` collapses submenus into their parent list using a `"Parent > Child"` label prefix (`"Recent > a.txt"`). This is deliberate: a flat list is trivial to render in any UI, and most fallback menus are one level deep anyway. If you need hierarchical rendering, walk the `Menu` directly rather than using `flatten()`.

### Dispatching clicks from the fallback

When the user clicks a fallback item, call `trigger` with the item's ID. This routes through the same activation callback used by the native path, so your action-handling code lives in one place.

    // In your Slint UI, when a fallback item is clicked:
    gm.trigger("file.open");

You do not need to distinguish native vs fallback in your callback — both arrive as the same `&str` ID.

### KDE Plasma: with and without a global menu

This is the one platform where "is there a global menu?" is not a property of the desktop environment but of the user's panel configuration, so it deserves its own explanation.

**KDE Plasma with the global menu enabled.** KWin exports `org_kde_kwin_appmenu_manager`, and the Plasma panel hosts the "Global Menu" applet. The library detects the manager during a Wayland roundtrip, exports a `com.canonical.dbusmenu` object on the session bus, and tells KWin the bus name and object path via `set_address`. KWin forwards the menu to the applet. Clicks arrive as D-Bus `Event("clicked")` on your exported object and are routed to your activation callback. `is_active()` returns `true`, and `on_fallback` is called with `show = false`.

**KDE Plasma without the global menu (applet removed or disabled).** KWin still exports `org_kde_kwin_appmenu_manager` — the protocol is present regardless of whether the applet is installed — so the library successfully attaches and reports `is_active() == true`. However, nothing displays the menu, because no panel widget is listening. **This is the tricky case:** the library cannot tell whether the applet is present. From the library's perspective the attach succeeded. The menu is exported, clicks would work if anything rendered it, but the user sees no menu.

The practical consequence: on KDE you should **also** register a fallback and show your in-window menu if the user has configured the app to do so — or expose a setting. A robust pattern is to always keep your fallback UI available on KDE and let the user toggle between "use the panel's global menu" and "show the menu in the window". A minimal version:

    let gm = GlobalMenu::attach(ui.window(), menu, on_activate);

    // Always wire up the fallback, even if is_active() is true on KDE.
    let ui_weak = ui.as_weak();
    gm.on_fallback(move |show, menus| {
        // `show` is false when KDE attached; we still keep the fallback built
        // so the user can toggle it on if they prefer in-window menus.
        let Some(ui) = ui_weak.upgrade() else { return };
        ui.set_fallback_menus(convert_to_slint_model(menus));
        if show {
            ui.set_fallback_visible(true);
        }
    });

    // Let the user force the in-window menu even on KDE.
    let gm2 = gm.clone();
    ui.on_prefer_in_window(move || {
        ui.set_fallback_visible(true);
    });

The key point: **`is_active() == true` on KDE does not guarantee a visible menu.** It only guarantees that the protocol handshake succeeded. Whether the panel renders it is up to the user's Plasma configuration, and the library has no way to query that. Design your app so the fallback is never permanently unreachable.

| KDE configuration | `is_active()` | `on_fallback(show=…)` | User sees |
|---|---|---|---|
| Global Menu applet installed & enabled | `true` | `false` | Panel menu (native) |
| Applet removed / disabled | `true` | `false` | **Nothing** — you must offer the fallback manually |
| Not KDE (GNOME, X11, Windows) | `false` | `true` | Your in-window fallback |

---

## 5. API reference

### `Menu`

    Menu::new() -> Menu
    .menu(title: impl Into<String>, items: impl IntoIterator<Item = Item>) -> Menu
    .flatten(&self) -> Vec<FlatMenu>

Build a whole menu bar. `title` supports `&` mnemonics. `flatten()` is only needed if you want the fallback data directly; normally you get it through `on_fallback`.

### `Item`

    Item::new(id: impl Into<String>, label: impl Into<String>) -> Item
    Item::separator() -> Item
    Item::submenu(label: impl Into<String>, items: impl IntoIterator<Item = Item>) -> Item

    .shortcut(self, shortcut: impl Into<String>) -> Item   // "Ctrl+Shift+S"
    .enabled(self, enabled: bool) -> Item
    .checked(self, checked: bool) -> Item                  // shows a checkmark

`id` is what your activation callback receives. `label` supports `&` mnemonics. `checked` is `None` by default (not checkable); `checked(true)` / `checked(false)` make it a checkbox.

### `GlobalMenu`

    GlobalMenu::attach(
        window: &slint::Window,
        menu: Menu,
        on_activate: impl Fn(&str) + 'static,
    ) -> GlobalMenu

    .is_active(&self) -> bool
    .on_attached(&self, f: impl Fn(bool) + 'static)      // one-shot
    .on_fallback(&self, f: impl Fn(bool, &[FlatMenu]) + 'static) // repeats on set_menu
    .trigger(&self, id: &str)
    .set_menu(&self, menu: Menu)

### Types exported at the crate root

`Menu`, `Item`, `GlobalMenu`, `FlatMenu`, `FlatItem`.

---

## 6. Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| Menu never appears on Wayland | `attach` called before `ui.show()` | Show the window first; the library retries for ~5s |
| Menu appears then disappears immediately | Return value of `attach` not bound | `let _global_menu = ...` |
| `on_fallback` fires with `show = true` on KDE | Global Menu applet not installed | Expected — offer your in-window fallback as a user option |
| Shortcuts show but don't trigger | Library displays shortcuts; it doesn't register them | Handle the key in your app (Slint `FocusScope` or platform input) |
| `Ctrl+O` acts as `Cmd+O` on macOS | Deliberate remap in `macos.rs` | Intended; `Ctrl` maps to `Super` on macOS by design |
| D-Bus errors on Linux | No session bus | `zbus` logs a warning and the fallback is used; check `$DBUS_SESSION_BUS_ADDRESS` |
| No diagnostics | `log` not initialized | `RUST_LOG=slint_global_menu=info` and install `env_logger` |

---

## 7. Platform behaviour summary

| | Cutefish (Wayland) | KDE Plasma (Wayland) | macOS | GNOME / X11 / Windows |
|---|---|---|---|---|
| Native menu bar | Yes, Cutefish protocol | Yes, via KWin + D-Bus | Yes, `NSMenu` | No |
| D-Bus required | No | Yes (session bus) | No | No |
| Shortcut display | Yes | Yes | Yes (Cmd remap) | Your fallback UI |
| Checkmarks | Yes | Yes | Yes | Your fallback UI |
| `on_fallback` used | No (`show=false`) | Only if you opt in manually | No | Yes (`show=true`) |
| Known caveat | Protocol must be supported by the compositor | Applet may be absent while `is_active()` is true | Main-thread `init_for_nsapp` required | None |

---

## 8. Minimal fallback UI pattern

If you only want the simplest possible integration — native menu when available, in-window menu otherwise — this is the whole pattern:

    let gm = GlobalMenu::attach(ui.window(), menu, on_activate);

    let ui_weak = ui.as_weak();
    gm.on_fallback(move |show, menus| {
        let Some(ui) = ui_weak.upgrade() else { return };
        ui.set_show_custom_menu(show);
        if show {
            ui.set_custom_menus(convert_to_slint_model(menus));
        }
    });

Then in Slint, render `custom_menus` as a row of buttons with a popup per menu, and call `gm.trigger(item.id)` on click. That is the entire fallback contract: `show` tells you whether to draw it, `menus` tells you what to draw, and `trigger` dispatches the click back through the same callback the native path uses.

---

*This document describes the crate at version 0.2.0. For backend internals (D-Bus object layout, Cutefish protocol bindings, macOS `muda` integration), see the module-level documentation in `dbusmenu.rs`, `wayland.rs`, and `macos.rs`.*