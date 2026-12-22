use crate::menu::{strip_mnemonic, Item, Kind, Menu};
use muda::{
    accelerator::{Accelerator, Code, Modifiers},
    CheckMenuItem, Menu as MudaMenu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

type MacCallback = Rc<dyn Fn(String)>;

thread_local! {
    static MAC_CALLBACKS: RefCell<HashMap<u64, MacCallback>> = RefCell::new(HashMap::new());
    static GLOBAL_POLLER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

fn ensure_global_poller() {
    GLOBAL_POLLER.with(|poller| {
        let mut poller = poller.borrow_mut();
        if poller.is_some() {
            return;
        }
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(20), move || {
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                if let Some((key_str, action_id)) = event.id.0.split_once(':') {
                    if let Ok(key) = key_str.parse::<u64>() {
                        let cb = MAC_CALLBACKS.with(|c| c.borrow().get(&key).cloned());
                        if let Some(cb) = cb {
                            cb(action_id.to_owned());
                        }
                    }
                }
            }
        });
        *poller = Some(timer);
    });
}

pub(crate) struct Attachment {
    key: u64,
    menu: MudaMenu,
}

impl Attachment {
    pub(crate) fn update_menu(&mut self, menu: &Menu) {
        let new_menu = build_muda_menu(self.key, menu);
        new_menu.init_for_nsapp();
        self.menu = new_menu;
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        MAC_CALLBACKS.with(|c| c.borrow_mut().remove(&self.key));
        let is_empty = MAC_CALLBACKS.with(|c| c.borrow().is_empty());
        if is_empty {
            GLOBAL_POLLER.with(|p| {
                if let Some(timer) = p.borrow_mut().take() {
                    timer.stop();
                }
            });
            MudaMenu::new().init_for_nsapp();
        }
    }
}

pub(crate) fn attach(key: u64, menu: &Menu, on_activate: impl Fn(String) + 'static) -> Attachment {
    MAC_CALLBACKS.with(|c| c.borrow_mut().insert(key, Rc::new(on_activate)));
    ensure_global_poller();

    let muda_menu = build_muda_menu(key, menu);
    muda_menu.init_for_nsapp();

    Attachment {
        key,
        menu: muda_menu,
    }
}

fn build_muda_menu(key: u64, menu: &Menu) -> MudaMenu {
    debug_assert!(
        objc2_foundation::MainThreadMarker::new().is_some(),
        "muda::Menu::init_for_nsapp must run on the main thread"
    );
    let root = MudaMenu::new();

    // On macOS, the first submenu in NSApp's main menu is always the Application menu.
    let app_menu = Submenu::new("App", true);
    let _ = app_menu.append_items(&[
        &PredefinedMenuItem::about(None, None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::services(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::hide(None),
        &PredefinedMenuItem::hide_others(None),
        &PredefinedMenuItem::show_all(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::quit(None),
    ]);
    let _ = root.append(&app_menu);

    for top in &menu.top {
        let sub = build_submenu(key, &strip_mnemonic(&top.label), &top.children);
        let _ = root.append(&sub);
    }

    root
}

fn build_submenu(key: u64, title: &str, children: &[Item]) -> Submenu {
    let sub = Submenu::new(title, true);

    for child in children {
        match &child.kind {
            Kind::Separator => {
                let _ = sub.append(&PredefinedMenuItem::separator());
            }
            Kind::Action(id) => {
                let namespaced_id = format!("{key}:{id}");
                let label = strip_mnemonic(&child.label);
                let accel = parse_accelerator(&child.shortcut);
                if let Some(checked) = child.checked {
                    let item =
                        CheckMenuItem::with_id(namespaced_id, label, child.enabled, checked, accel);
                    let _ = sub.append(&item);
                } else {
                    let item = MenuItem::with_id(namespaced_id, label, child.enabled, accel);
                    let _ = sub.append(&item);
                }
            }
            Kind::Submenu => {
                let nested = build_submenu(key, &strip_mnemonic(&child.label), &child.children);
                let _ = sub.append(&nested);
            }
        }
    }

    sub
}

fn parse_accelerator(shortcut: &str) -> Option<Accelerator> {
    if shortcut.trim().is_empty() {
        return None;
    }
    let mut mods = Modifiers::empty();
    let mut key_code = None;

    for part in shortcut.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            // Map Ctrl -> Cmd (SUPER) on macOS so "Ctrl+O" becomes Cmd+O natively
            "ctrl" | "control" | "super" | "meta" | "cmd" => mods |= Modifiers::SUPER,
            "shift" => mods |= Modifiers::SHIFT,
            "alt" | "option" => mods |= Modifiers::ALT,
            "esc" | "escape" => key_code = Some(Code::Escape),
            "tab" => key_code = Some(Code::Tab),
            "backspace" => key_code = Some(Code::Backspace),
            "ret" | "return" | "enter" => key_code = Some(Code::Enter),
            "del" | "delete" => key_code = Some(Code::Delete),
            "ins" | "insert" => key_code = Some(Code::Insert),
            "home" => key_code = Some(Code::Home),
            "end" => key_code = Some(Code::End),
            "pageup" | "pgup" => key_code = Some(Code::PageUp),
            "pagedown" | "pgdown" => key_code = Some(Code::PageDown),
            "left" => key_code = Some(Code::ArrowLeft),
            "up" => key_code = Some(Code::ArrowUp),
            "right" => key_code = Some(Code::ArrowRight),
            "down" => key_code = Some(Code::ArrowDown),
            "space" => key_code = Some(Code::Space),
            "0" => key_code = Some(Code::Digit0),
            "1" => key_code = Some(Code::Digit1),
            "2" => key_code = Some(Code::Digit2),
            "3" => key_code = Some(Code::Digit3),
            "4" => key_code = Some(Code::Digit4),
            "5" => key_code = Some(Code::Digit5),
            "6" => key_code = Some(Code::Digit6),
            "7" => key_code = Some(Code::Digit7),
            "8" => key_code = Some(Code::Digit8),
            "9" => key_code = Some(Code::Digit9),
            "a" => key_code = Some(Code::KeyA),
            "b" => key_code = Some(Code::KeyB),
            "c" => key_code = Some(Code::KeyC),
            "d" => key_code = Some(Code::KeyD),
            "e" => key_code = Some(Code::KeyE),
            "f" => key_code = Some(Code::KeyF),
            "g" => key_code = Some(Code::KeyG),
            "h" => key_code = Some(Code::KeyH),
            "i" => key_code = Some(Code::KeyI),
            "j" => key_code = Some(Code::KeyJ),
            "k" => key_code = Some(Code::KeyK),
            "l" => key_code = Some(Code::KeyL),
            "m" => key_code = Some(Code::KeyM),
            "n" => key_code = Some(Code::KeyN),
            "o" => key_code = Some(Code::KeyO),
            "p" => key_code = Some(Code::KeyP),
            "q" => key_code = Some(Code::KeyQ),
            "r" => key_code = Some(Code::KeyR),
            "s" => key_code = Some(Code::KeyS),
            "t" => key_code = Some(Code::KeyT),
            "u" => key_code = Some(Code::KeyU),
            "v" => key_code = Some(Code::KeyV),
            "w" => key_code = Some(Code::KeyW),
            "x" => key_code = Some(Code::KeyX),
            "y" => key_code = Some(Code::KeyY),
            "z" => key_code = Some(Code::KeyZ),
            "f1" => key_code = Some(Code::F1),
            "f2" => key_code = Some(Code::F2),
            "f3" => key_code = Some(Code::F3),
            "f4" => key_code = Some(Code::F4),
            "f5" => key_code = Some(Code::F5),
            "f6" => key_code = Some(Code::F6),
            "f7" => key_code = Some(Code::F7),
            "f8" => key_code = Some(Code::F8),
            "f9" => key_code = Some(Code::F9),
            "f10" => key_code = Some(Code::F10),
            "f11" => key_code = Some(Code::F11),
            "f12" => key_code = Some(Code::F12),
            "-" | "minus" => key_code = Some(Code::Minus),
            "=" | "equal" | "plus" => key_code = Some(Code::Equal),
            "," | "comma" => key_code = Some(Code::Comma),
            "." | "period" => key_code = Some(Code::Period),
            "/" | "slash" => key_code = Some(Code::Slash),
            _ => {}
        }
    }

    key_code.map(|code| Accelerator::new(if mods.is_empty() { None } else { Some(mods) }, code))
}
