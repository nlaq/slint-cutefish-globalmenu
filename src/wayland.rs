use crate::menu::{strip_mnemonic, Item, Kind, Menu};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::{
    protocol::{wl_registry, wl_surface::WlSurface},
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};
use wayland_protocols_plasma::appmenu::client::{
    org_kde_kwin_appmenu::{self, OrgKdeKwinAppmenu},
    org_kde_kwin_appmenu_manager::{self, OrgKdeKwinAppmenuManager},
};

#[allow(dead_code, non_camel_case_types, non_upper_case_globals, non_snake_case)]
pub mod cutefish_protocol {
    use wayland_client;
    use wayland_client::protocol::*;

    include!(concat!(env!("OUT_DIR"), "/cutefish-main-menu-v1_client_api.rs"));
}

use cutefish_protocol::{
    cutefish_main_menu_manager_v1::{self, CutefishMainMenuManagerV1},
    cutefish_menu_item_v1::{self, CutefishMenuItemV1},
    cutefish_menu_v1::{self, CutefishMenuV1},
};

pub(crate) enum Failure {
    NotReady,
    Unsupported(String),
}

enum BackendImpl {
    Cutefish(Box<CutefishBackend>),
    Kde {
        appmenu: OrgKdeKwinAppmenu,
        conn: Connection,
        _queue: EventQueue<RegistryState>,
    },
}

pub(crate) struct Attachment {
    inner: BackendImpl,
}

impl Attachment {
    pub(crate) fn update_menu(&mut self, menu: &Menu) {
        if let BackendImpl::Cutefish(cf) = &mut self.inner {
            cf.rebuild(menu);
        }
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        match &mut self.inner {
            BackendImpl::Cutefish(cf) => cf.cleanup(),
            BackendImpl::Kde { appmenu, conn, .. } => {
                appmenu.release();
                let _ = conn.flush();
            }
        }
    }
}

#[derive(Default)]
struct RegistryState {
    cutefish_manager: Option<CutefishMainMenuManagerV1>,
    kde_manager: Option<OrgKdeKwinAppmenuManager>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for RegistryState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            if interface == CutefishMainMenuManagerV1::interface().name {
                let v = version.min(CutefishMainMenuManagerV1::interface().version);
                state.cutefish_manager = Some(registry.bind(name, v, qh, ()));
            } else if interface == OrgKdeKwinAppmenuManager::interface().name {
                let v = version.min(OrgKdeKwinAppmenuManager::interface().version);
                state.kde_manager = Some(registry.bind(name, v, qh, ()));
            }
        }
    }
}

impl Dispatch<CutefishMainMenuManagerV1, ()> for RegistryState {
    fn event(
        _: &mut Self,
        _: &CutefishMainMenuManagerV1,
        _: cutefish_main_menu_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<OrgKdeKwinAppmenuManager, ()> for RegistryState {
    fn event(
        _: &mut Self,
        _: &OrgKdeKwinAppmenuManager,
        _: org_kde_kwin_appmenu_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<OrgKdeKwinAppmenu, ()> for RegistryState {
    fn event(
        _: &mut Self,
        _: &OrgKdeKwinAppmenu,
        _: org_kde_kwin_appmenu::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

struct CutefishDispatchState {
    on_activate: Rc<dyn Fn(String)>,
}

impl Dispatch<CutefishMainMenuManagerV1, ()> for CutefishDispatchState {
    fn event(
        _: &mut Self,
        _: &CutefishMainMenuManagerV1,
        _: cutefish_main_menu_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<CutefishMenuV1, ()> for CutefishDispatchState {
    fn event(
        _: &mut Self,
        menu: &CutefishMenuV1,
        event: cutefish_menu_v1::Event,
        _: &(),
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let cutefish_menu_v1::Event::WillOpen { serial } = event {
            menu.ready(serial);
            let _ = conn.flush();
        }
    }
}

impl Dispatch<CutefishMenuItemV1, Option<String>> for CutefishDispatchState {
    fn event(
        state: &mut Self,
        _: &CutefishMenuItemV1,
        event: cutefish_menu_item_v1::Event,
        action_id: &Option<String>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let cutefish_menu_item_v1::Event::Activated { .. } = event {
            if let Some(id) = action_id {
                (state.on_activate)(id.clone());
            }
        }
    }
}

struct CutefishBackend {
    conn: Connection,
    surface: WlSurface,
    manager: CutefishMainMenuManagerV1,
    queue: Rc<RefCell<EventQueue<CutefishDispatchState>>>,
    state: Rc<RefCell<CutefishDispatchState>>,
    root_menu: Option<CutefishMenuV1>,
    menus: Vec<CutefishMenuV1>,
    items: Vec<CutefishMenuItemV1>,
    poll_timer: slint::Timer,
}

impl CutefishBackend {
    fn new(
        conn: Connection,
        surface: WlSurface,
        manager: CutefishMainMenuManagerV1,
        menu: &Menu,
        on_activate: impl Fn(String) + 'static,
    ) -> Result<Self, Failure> {
        let queue = Rc::new(RefCell::new(conn.new_event_queue::<CutefishDispatchState>()));
        let state = Rc::new(RefCell::new(CutefishDispatchState {
            on_activate: Rc::new(on_activate),
        }));

        let mut backend = Self {
            conn,
            surface,
            manager,
            queue,
            state,
            root_menu: None,
            menus: Vec::new(),
            items: Vec::new(),
            poll_timer: slint::Timer::default(),
        };

        backend.rebuild(menu);
        backend.start_polling();
        Ok(backend)
    }

    fn start_polling(&self) {
        let conn = self.conn.clone();
        let queue = Rc::clone(&self.queue);
        let state = Rc::clone(&self.state);

        self.poll_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(20),
            move || {
                let mut q = queue.borrow_mut();
                let mut st = state.borrow_mut();
                let _ = q.dispatch_pending(&mut *st);
                if let Some(guard) = q.prepare_read() {
                    let _ = guard.read();
                    let _ = q.dispatch_pending(&mut *st);
                }
                let _ = conn.flush();
            },
        );
    }

    fn rebuild(&mut self, menu: &Menu) {
        let qh = self.queue.borrow().handle();

        let new_root = self.manager.create_menu(&qh, ());
        let mut new_menus = Vec::new();
        let mut new_items = Vec::new();

        for (idx, top_item) in menu.top.iter().enumerate() {
            let clean_title = strip_mnemonic(&top_item.label);
            let wl_item = self
                .manager
                .create_item(cutefish_menu_item_v1::Kind::Normal, &qh, None);
            wl_item.set_title(clean_title.clone());
            wl_item.set_enabled(if top_item.enabled { 1 } else { 0 });

            let sub = self.build_submenu(&qh, &top_item.children, &mut new_menus, &mut new_items);
            if clean_title.eq_ignore_ascii_case("Help") {
                sub.set_role(cutefish_menu_v1::Role::Help);
            }
            wl_item.set_submenu(Some(&sub));
            new_root.insert_item(&wl_item, idx as u32);

            new_menus.push(sub);
            new_items.push(wl_item);
        }

        self.manager
            .set_main_menu(&self.surface, Some(&new_root));

        for item in self.items.drain(..) {
            item.destroy();
        }
        for m in self.menus.drain(..) {
            m.destroy();
        }
        if let Some(old_root) = self.root_menu.replace(new_root) {
            old_root.destroy();
        }

        self.menus = new_menus;
        self.items = new_items;
        let _ = self.conn.flush();
    }

    fn build_submenu(
        &self,
        qh: &QueueHandle<CutefishDispatchState>,
        children: &[Item],
        menus: &mut Vec<CutefishMenuV1>,
        items: &mut Vec<CutefishMenuItemV1>,
    ) -> CutefishMenuV1 {
        let wl_menu = self.manager.create_menu(qh, ());

        for (idx, child) in children.iter().enumerate() {
            match &child.kind {
                Kind::Separator => {
                    let sep = self.manager.create_item(
                        cutefish_menu_item_v1::Kind::Separator,
                        qh,
                        None,
                    );
                    wl_menu.insert_item(&sep, idx as u32);
                    items.push(sep);
                }
                Kind::Action(action_id) => {
                    let wl_item = self.manager.create_item(
                        cutefish_menu_item_v1::Kind::Normal,
                        qh,
                        Some(action_id.clone()),
                    );
                    wl_item.set_title(strip_mnemonic(&child.label));
                    wl_item.set_enabled(if child.enabled { 1 } else { 0 });
                    if let Some(checked) = child.checked {
                        wl_item.set_state(if checked {
                            cutefish_menu_item_v1::State::On
                        } else {
                            cutefish_menu_item_v1::State::Off
                        });
                    }
                    if !child.shortcut.is_empty() {
                        let (key, mods) = parse_xkb_shortcut(&child.shortcut);
                        wl_item.set_key_equivalent(key, mods);
                    }
                    wl_menu.insert_item(&wl_item, idx as u32);
                    items.push(wl_item);
                }
                Kind::Submenu => {
                    let wl_item =
                        self.manager
                            .create_item(cutefish_menu_item_v1::Kind::Normal, qh, None);
                    wl_item.set_title(strip_mnemonic(&child.label));
                    wl_item.set_enabled(if child.enabled { 1 } else { 0 });
                    let sub = self.build_submenu(qh, &child.children, menus, items);
                    wl_item.set_submenu(Some(&sub));
                    wl_menu.insert_item(&wl_item, idx as u32);
                    menus.push(sub);
                    items.push(wl_item);
                }
            }
        }
        wl_menu
    }

    fn cleanup(&mut self) {
        self.poll_timer.stop();
        self.manager.set_main_menu(&self.surface, None);
        for item in self.items.drain(..) {
            item.destroy();
        }
        for m in self.menus.drain(..) {
            m.destroy();
        }
        if let Some(root) = self.root_menu.take() {
            root.destroy();
        }
        self.manager.destroy();
        let _ = self.conn.flush();
    }
}

fn parse_xkb_shortcut(shortcut: &str) -> (String, cutefish_menu_item_v1::Modifier) {
    let mut mods = cutefish_menu_item_v1::Modifier::empty();
    let mut key = String::new();
    for part in shortcut.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "shift" => mods |= cutefish_menu_item_v1::Modifier::Shift,
            "ctrl" | "control" => mods |= cutefish_menu_item_v1::Modifier::Control,
            "alt" => mods |= cutefish_menu_item_v1::Modifier::Alt,
            "super" | "meta" | "win" | "cmd" => mods |= cutefish_menu_item_v1::Modifier::Super,
            "esc" | "escape" => key = "Escape".into(),
            "tab" => key = "Tab".into(),
            "backspace" => key = "BackSpace".into(),
            "ret" | "return" | "enter" => key = "Return".into(),
            "ins" | "insert" => key = "Insert".into(),
            "del" | "delete" => key = "Delete".into(),
            "home" => key = "Home".into(),
            "end" => key = "End".into(),
            "left" => key = "Left".into(),
            "up" => key = "Up".into(),
            "right" => key = "Right".into(),
            "down" => key = "Down".into(),
            "pageup" | "pgup" => key = "Page_Up".into(),
            "pagedown" | "pgdown" => key = "Page_Down".into(),
            "space" => key = "space".into(),
            "-" | "minus" => key = "minus".into(),
            "=" | "equal" | "plus" => key = "plus".into(),
            "," | "comma" => key = "comma".into(),
            "." | "period" => key = "period".into(),
            "/" | "slash" => key = "slash".into(),
            _ if part.chars().count() == 1 => key = part.to_uppercase(),
            _ if part.len() >= 2
                && part.starts_with(['f', 'F'])
                && part[1..].chars().all(|c| c.is_ascii_digit()) =>
            {
                key = part.to_uppercase();
            }
            _ => key = part.to_string(),
        }
    }
    (key, mods)
}

pub(crate) fn attach(
    window: &slint::WindowHandle,
    menu: &Menu,
    on_activate: impl Fn(String) + 'static,
    ensure_dbus: impl FnOnce() -> Result<(String, String), String>,
) -> Result<Attachment, Failure> {
    let surface_ptr = match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Wayland(h)) => h.surface,
        Ok(_) => return Err(Failure::Unsupported("not a Wayland window".into())),
        Err(_) => return Err(Failure::NotReady),
    };
    let display_ptr = match window.display_handle().map(|h| h.as_raw()) {
        Ok(RawDisplayHandle::Wayland(h)) => h.display,
        Ok(_) => return Err(Failure::Unsupported("not a Wayland display".into())),
        Err(_) => return Err(Failure::NotReady),
    };
    let backend = unsafe { Backend::from_foreign_display(display_ptr.as_ptr().cast()) };
    let conn = Connection::from_backend(backend);
    let mut queue = conn.new_event_queue::<RegistryState>();
    let qh = queue.handle();
    let mut state = RegistryState::default();
    let _registry = conn.display().get_registry(&qh, ());
    queue
        .roundtrip(&mut state)
        .map_err(|e| Failure::Unsupported(format!("Wayland roundtrip failed: {e}")))?;
    let surface = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface_ptr.as_ptr().cast()) }
        .ok()
        .and_then(|id| WlSurface::from_id(&conn, id).ok())
        .ok_or_else(|| Failure::Unsupported("could not wrap the window's wl_surface".into()))?;
    // 1. Prefer native 2026 Cutefish protocol (cutefish_main_menu_manager_v1)
    if let Some(cf_manager) = state.cutefish_manager {
        let cf = CutefishBackend::new(conn, surface, cf_manager, menu, on_activate)?;
        return Ok(Attachment {
            inner: BackendImpl::Cutefish(Box::new(cf)),
        });
    }
    // 2. Fallback to KDE Plasma / KWin (org_kde_kwin_appmenu_manager + D-Bus)
    if let Some(kde_manager) = state.kde_manager {
        let (bus_name, object_path) = ensure_dbus().map_err(Failure::Unsupported)?;
        let appmenu = kde_manager.create(&surface, &qh, ());
        appmenu.set_address(bus_name, object_path);
        conn.flush()
            .map_err(|e| Failure::Unsupported(format!("flush failed: {e}")))?;
        return Ok(Attachment {
            inner: BackendImpl::Kde {
                appmenu,
                conn,
                _queue: queue,
            },
        });
    }
    Err(Failure::Unsupported(
        "compositor advertises neither cutefish_main_menu_manager_v1 nor org_kde_kwin_appmenu_manager"
            .into(),
    ))
}