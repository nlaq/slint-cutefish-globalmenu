#[cfg(target_os = "linux")]
mod dbusmenu;
#[cfg(target_os = "macos")]
mod macos;
mod menu;
#[cfg(target_os = "linux")]
mod wayland;

pub use menu::{FlatItem, FlatMenu, Item, Menu};

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[cfg(target_os = "linux")]
use std::sync::{mpsc, Arc, Mutex, OnceLock};

type Callback = Rc<dyn Fn(&str)>;
type FallbackSync = Box<dyn Fn(bool, &[FlatMenu])>;

thread_local! {
    static CALLBACKS: RefCell<HashMap<u64, Callback>> = RefCell::new(HashMap::new());
}

static NEXT_KEY: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "linux")]
enum DbusCommand {
    Export {
        path: String,
        tree: Arc<Mutex<dbusmenu::Tree>>,
        on_activate: Arc<dyn Fn(String) + Send + Sync>,
        reply: mpsc::SyncSender<Result<(String, String), String>>,
    },
    LayoutUpdated {
        path: String,
        revision: u32,
    },
    Unexport {
        path: String,
    },
}

#[cfg(target_os = "linux")]
fn dbus_worker() -> &'static mpsc::Sender<DbusCommand> {
    static TX: OnceLock<mpsc::Sender<DbusCommand>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<DbusCommand>();
        std::thread::Builder::new()
            .name("slint-global-menu-dbus".into())
            .spawn(move || {
                let bus = match zbus::block_on(zbus::Connection::session()) {
                    Ok(b) => Some(b),
                    Err(e) => {
                        log::warn!("slint-global-menu: D-Bus session unavailable: {e}");
                        None
                    }
                };

                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        DbusCommand::Export {
                            path,
                            tree,
                            on_activate,
                            reply,
                        } => {
                            let res = match &bus {
                                None => Err("no D-Bus session bus".into()),
                                Some(bus) => match bus.unique_name() {
                                    None => Err("session bus has no unique name".into()),
                                    Some(name) => {
                                        let name = name.to_string();
                                        let service = dbusmenu::Service { tree, on_activate };
                                        zbus::block_on(
                                            bus.object_server().at(path.as_str(), service),
                                        )
                                        .map(|_| (name, path))
                                        .map_err(|e| format!("could not export dbusmenu: {e}"))
                                    }
                                },
                            };
                            let _ = reply.send(res);
                        }
                        DbusCommand::LayoutUpdated { path, revision } => {
                            if let Some(bus) = &bus {
                                let _ = zbus::block_on(bus.emit_signal(
                                    None::<&str>,
                                    path.as_str(),
                                    dbusmenu::IFACE,
                                    "LayoutUpdated",
                                    &(revision, 0i32),
                                ));
                            }
                        }
                        DbusCommand::Unexport { path } => {
                            if let Some(bus) = &bus {
                                let _ = zbus::block_on(
                                    bus.object_server()
                                        .remove::<dbusmenu::Service, _>(path.as_str()),
                                );
                            }
                        }
                    }
                }
            })
            .expect("failed to spawn dbus worker thread");
        tx
    })
}

#[cfg(target_os = "linux")]
const MAX_TRIES: u32 = 50;

enum PlatformAttachment {
    #[cfg(target_os = "linux")]
    Wayland(wayland::Attachment),
    #[cfg(target_os = "macos")]
    Macos(macos::Attachment),
}

impl PlatformAttachment {
    fn update_menu(&mut self, menu: &Menu) {
        match self {
            #[cfg(target_os = "linux")]
            Self::Wayland(w) => w.update_menu(menu),
            #[cfg(target_os = "macos")]
            Self::Macos(m) => m.update_menu(menu),
        }
    }
}

enum Status {
    Pending,
    Active(PlatformAttachment),
    Unavailable,
}

struct Inner {
    key: u64,
    #[cfg(target_os = "linux")]
    path: String,
    #[cfg(target_os = "linux")]
    dbus_exported: Cell<bool>,
    menu: RefCell<Menu>,
    #[cfg(target_os = "linux")]
    tree: Arc<Mutex<dbusmenu::Tree>>,
    #[cfg(target_os = "linux")]
    window: slint::WindowHandle,
    status: RefCell<Status>,
    tries: Cell<u32>,
    on_attached: RefCell<Option<Box<dyn Fn(bool)>>>,
    fallback_sync: RefCell<Option<FallbackSync>>,
    timer: slint::Timer,
}

pub struct GlobalMenu {
    inner: Rc<Inner>,
}

impl GlobalMenu {
    pub fn attach(window: &slint::Window, menu: Menu, on_activate: impl Fn(&str) + 'static) -> Self {
        let key = NEXT_KEY.fetch_add(1, Ordering::Relaxed);
        CALLBACKS.with(|c| c.borrow_mut().insert(key, Rc::new(on_activate)));

        #[cfg(target_os = "linux")]
        let tree = {
            let mut t = dbusmenu::Tree::default();
            t.replace(&menu);
            Arc::new(Mutex::new(t))
        };

        let inner = Rc::new(Inner {
            key,
            #[cfg(target_os = "linux")]
            path: format!("/MenuBar/{key}"),
            #[cfg(target_os = "linux")]
            dbus_exported: Cell::new(false),
            menu: RefCell::new(menu),
            #[cfg(target_os = "linux")]
            tree,
            #[cfg(target_os = "linux")]
            window: window.window_handle(),
            status: RefCell::new(Status::Pending),
            tries: Cell::new(0),
            on_attached: RefCell::new(None),
            fallback_sync: RefCell::new(None),
            timer: slint::Timer::default(),
        });

        #[cfg(not(target_os = "linux"))]
        let _ = window;

        if !Inner::try_attach(&inner) {
            let weak = Rc::downgrade(&inner);
            inner
                .timer
                .start(slint::TimerMode::Repeated, Duration::from_millis(100), move || {
                    if let Some(inner) = weak.upgrade() {
                        Inner::try_attach(&inner);
                    }
                });
        }

        GlobalMenu { inner }
    }

    pub fn is_active(&self) -> bool {
        matches!(*self.inner.status.borrow(), Status::Active(_))
    }

    pub fn on_attached(&self, f: impl Fn(bool) + 'static) {
        match *self.inner.status.borrow() {
            Status::Pending => {}
            Status::Active(_) => return f(true),
            Status::Unavailable => return f(false),
        }
        *self.inner.on_attached.borrow_mut() = Some(Box::new(f));
    }

    /// Registers a single callback for apps that draw their own custom fallback menu
    /// on desktops without global menus (e.g., GNOME, X11, Windows).
    ///
    /// Calls `sync(should_show, &menus)` once attachment resolves and automatically
    /// re-runs whenever `set_menu(...)` is called.
    pub fn on_fallback(&self, sync: impl Fn(bool, &[FlatMenu]) + 'static) {
        let sync: FallbackSync = Box::new(sync);

        match *self.inner.status.borrow() {
            Status::Pending => {}
            Status::Active(_) => sync(false, &self.inner.menu.borrow().flatten()),
            Status::Unavailable => sync(true, &self.inner.menu.borrow().flatten()),
        }

        *self.inner.fallback_sync.borrow_mut() = Some(sync);
    }

    /// Triggers an action ID manually (used when an item is clicked in a custom fallback UI).
    pub fn trigger(&self, id: &str) {
        invoke_callback(self.inner.key, id.to_owned());
    }

    pub fn set_menu(&self, menu: Menu) {
        *self.inner.menu.borrow_mut() = menu.clone();

        if let Status::Active(ref mut attachment) = *self.inner.status.borrow_mut() {
            attachment.update_menu(&menu);
        }

        if let Some(ref sync) = *self.inner.fallback_sync.borrow() {
            let show = matches!(*self.inner.status.borrow(), Status::Unavailable);
            sync(show, &menu.flatten());
        }

        #[cfg(target_os = "linux")]
        {
            let revision = {
                let mut tree = self.inner.tree.lock().unwrap();
                tree.replace(&menu);
                tree.revision
            };
            if self.inner.dbus_exported.get() {
                let _ = dbus_worker().send(DbusCommand::LayoutUpdated {
                    path: self.inner.path.clone(),
                    revision,
                });
            }
        }
    }
}

impl Inner {
    #[cfg(target_os = "linux")]
    fn ensure_dbus_exported(&self) -> Result<(String, String), String> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let key = self.key;

        dbus_worker()
            .send(DbusCommand::Export {
                path: self.path.clone(),
                tree: self.tree.clone(),
                on_activate: Arc::new(move |id: String| {
                    invoke_callback(key, id);
                }),
                reply: reply_tx,
            })
            .map_err(|_| "D-Bus worker thread terminated".to_string())?;

        let result = reply_rx
            .recv()
            .map_err(|_| "D-Bus worker did not respond".to_string())?;

        if result.is_ok() {
            self.dbus_exported.set(true);
        }
        result
    }

    fn try_attach(this: &Rc<Inner>) -> bool {
        #[cfg(target_os = "macos")]
        {
            let key = this.key;
            let att =
                macos::attach(key, &this.menu.borrow(), move |id| invoke_callback(key, id));
            this.finish(Status::Active(PlatformAttachment::Macos(att)), None);
            return true;
        }
        #[cfg(target_os = "linux")]
        {
            let key = this.key;
            let menu_snapshot = this.menu.borrow().clone();
            let result = wayland::attach(
                &this.window,
                &menu_snapshot,
                move |id| invoke_callback(key, id),
                || this.ensure_dbus_exported(),
            );
            match result {
                Ok(attachment) => {
                    this.finish(Status::Active(PlatformAttachment::Wayland(attachment)), None);
                    return true;
                }
                Err(wayland::Failure::Unsupported(reason)) => {
                    this.finish(Status::Unavailable, Some(reason));
                    return true;
                }
                Err(wayland::Failure::NotReady) => {
                    let tries = this.tries.get() + 1;
                    this.tries.set(tries);
                    if tries >= MAX_TRIES {
                        this.finish(
                            Status::Unavailable,
                            Some("window never became available".into()),
                        );
                        return true;
                    }
                    return false;
                }
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = this.tries.get();
            this.finish(
                Status::Unavailable,
                Some("unsupported OS for global menu".into()),
            );
            true
        }
    }

    fn finish(&self, status: Status, reason: Option<String>) {
        self.timer.stop();
        let active = matches!(status, Status::Active(_));
        if let Some(r) = &reason {
            log::info!("slint-global-menu: falling back to in-window menu: {r}");
        }
        *self.status.borrow_mut() = status;
        if let Some(f) = self.on_attached.borrow_mut().take() {
            f(active);
        }
        if let Some(ref sync) = *self.fallback_sync.borrow() {
            sync(!active, &self.menu.borrow().flatten());
        }
    }
}

fn invoke_callback(key: u64, id: String) {
    let _ = slint::invoke_from_event_loop(move || {
        let cb = CALLBACKS.with(|c| c.borrow().get(&key).cloned());
        if let Some(cb) = cb {
            cb(&id);
        }
    });
}

impl Drop for GlobalMenu {
    fn drop(&mut self) {
        let inner = &self.inner;
        inner.timer.stop();
        CALLBACKS.with(|c| c.borrow_mut().remove(&inner.key));
        #[cfg(target_os = "linux")]
        if inner.dbus_exported.get() {
            let _ = dbus_worker().send(DbusCommand::Unexport {
                path: inner.path.clone(),
            });
        }
        *inner.status.borrow_mut() = Status::Unavailable;
    }
}