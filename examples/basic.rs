//! Run on a KDE Plasma / Cutefish Wayland session:  `cargo run --example basic`

use slint_global_menu::{GlobalMenu, Item, Menu};

slint::slint! {
    export component App inherits Window {
        title: "Global menu demo";
        preferred-width: 420px;
        preferred-height: 200px;
        in property <string> status: "Use the menu in the top bar";
        Text { text: root.status; }
    }
}

fn menu(word_wrap: bool) -> Menu {
    Menu::new()
        .menu("&File", [
            Item::new("file.open", "&Open…").shortcut("Ctrl+O"),
            Item::submenu("Open &Recent", [Item::new("recent.1", "notes.txt")]),
            Item::separator(),
            Item::new("file.quit", "&Quit").shortcut("Ctrl+Q"),
        ])
        .menu("&View", [Item::new("view.wrap", "Word wrap").checked(word_wrap)])
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = App::new()?;
    ui.show()?;

    let weak = ui.as_weak();
    let wrap = std::rc::Rc::new(std::cell::Cell::new(false));
    let global_menu = std::rc::Rc::new(std::cell::RefCell::new(None::<GlobalMenu>));

    let gm = {
        let global_menu = global_menu.clone();
        let wrap = wrap.clone();
        GlobalMenu::attach(ui.window(), menu(false), move |id| {
            match id {
                "file.quit" => { let _ = slint::quit_event_loop(); }
                "view.wrap" => {
                    wrap.set(!wrap.get());
                    if let Some(gm) = global_menu.borrow().as_ref() {
                        gm.set_menu(menu(wrap.get()));
                    }
                }
                _ => {}
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_status(format!("clicked: {id}").into());
            }
        })
    };
    gm.on_attached(|ok| println!("global menu active: {ok}"));
    *global_menu.borrow_mut() = Some(gm);

    slint::run_event_loop()
}
