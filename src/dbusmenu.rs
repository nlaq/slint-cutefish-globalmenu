//! A minimal but complete `com.canonical.dbusmenu` service for a static-ish menu bar.

use crate::menu::{Item, Kind, Menu};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Structure, Type, Value};
use zbus::{fdo, interface};

pub(crate) const IFACE: &str = "com.canonical.dbusmenu";

type Props = HashMap<String, OwnedValue>;

fn owned<'a, T: Into<Value<'a>>>(v: T) -> OwnedValue {
    let value: Value<'a> = v.into();
    value.try_to_owned().expect("value without file descriptors")
}

/// `(ia{sv}av)` as used by `GetLayout`.
#[derive(Debug, Type, Serialize, Deserialize)]
struct Layout {
    id: i32,
    props: HashMap<String, OwnedValue>,
    children: Vec<OwnedValue>,
}

/// Explicit `Into<Value>` so `Layout` nests as a D-Bus `(ia{sv}av)` structure.
impl<'a> From<Layout> for Value<'a> {
    fn from(layout: Layout) -> Self {
        let structure = Structure::from((layout.id, layout.props, layout.children));
        Value::Structure(structure)
    }
}

struct Entry {
    label: String,
    kind: Kind,
    enabled: bool,
    shortcut: Vec<Vec<String>>,
    checked: Option<bool>,
    children: Vec<i32>,
}

/// Flattened menu. Entry `i` has dbusmenu id `i + 1`; id 0 is the invisible root.
#[derive(Default)]
pub(crate) struct Tree {
    entries: Vec<Entry>,
    top: Vec<i32>,
    pub(crate) revision: u32,
}

impl Tree {
    pub(crate) fn replace(&mut self, menu: &Menu) {
        self.entries.clear();
        self.top = menu.top.iter().map(|item| self.push(item)).collect();
        self.revision += 1;
    }

    fn push(&mut self, item: &Item) -> i32 {
        self.entries.push(Entry {
            label: to_dbus_label(&item.label),
            kind: item.kind.clone(),
            enabled: item.enabled,
            shortcut: parse_shortcut(&item.shortcut),
            checked: item.checked,
            children: Vec::new(),
        });
        let id = self.entries.len() as i32;
        let children: Vec<i32> = item.children.iter().map(|c| self.push(c)).collect();
        self.entries[id as usize - 1].children = children;
        id
    }

    fn entry(&self, id: i32) -> Option<&Entry> {
        usize::try_from(id - 1)
            .ok()
            .and_then(|i| self.entries.get(i))
    }

    fn props(&self, id: i32) -> Option<Props> {
        let mut p = Props::new();
        if id == 0 {
            p.insert("children-display".into(), owned("submenu"));
            return Some(p);
        }
        let e = self.entry(id)?;
        match &e.kind {
            Kind::Separator => {
                p.insert("type".into(), owned("separator"));
            }
            kind => {
                p.insert("label".into(), owned(e.label.clone()));
                p.insert("enabled".into(), owned(e.enabled));
                if matches!(kind, Kind::Submenu) {
                    p.insert("children-display".into(), owned("submenu"));
                }
                if !e.shortcut.is_empty() {
                    let sc = Value::new(e.shortcut.clone()).try_to_owned().ok()?;
                    p.insert("shortcut".into(), sc);
                }
                if let Some(on) = e.checked {
                    p.insert("toggle-type".into(), owned("checkmark"));
                    p.insert("toggle-state".into(), owned(on as i32));
                }
            }
        }
        Some(p)
    }

    fn layout(&self, id: i32, depth: i32) -> Option<Layout> {
        let props = self.props(id)?;
        let child_ids: &[i32] = if id == 0 {
            &self.top
        } else {
            &self.entry(id)?.children
        };
        let children = if depth == 0 {
            Vec::new()
        } else {
            let next = if depth > 0 { depth - 1 } else { -1 };
            child_ids
                .iter()
                .filter_map(|&c| self.layout(c, next))
                .map(owned)
                .collect()
        };
        Some(Layout {
            id,
            props,
            children,
        })
    }

    fn action(&self, id: i32) -> Option<&str> {
        match &self.entry(id)?.kind {
            Kind::Action(a) if self.entry(id)?.enabled => Some(a),
            _ => None,
        }
    }
}

pub(crate) struct Service {
    pub(crate) tree: Arc<Mutex<Tree>>,
    pub(crate) on_activate: Arc<dyn Fn(String) + Send + Sync>,
}

#[interface(name = "com.canonical.dbusmenu")]
impl Service {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> fdo::Result<(u32, Layout)> {
        let tree = self.tree.lock().unwrap();
        let layout = tree
            .layout(parent_id, recursion_depth)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("unknown menu id {parent_id}")))?;
        Ok((tree.revision, layout))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, Props)> {
        let tree = self.tree.lock().unwrap();
        let ids = if ids.is_empty() {
            (0..=tree.entries.len() as i32).collect()
        } else {
            ids
        };
        ids.into_iter()
            .filter_map(|id| tree.props(id).map(|p| (id, p)))
            .collect()
    }

    fn get_property(&self, id: i32, name: String) -> fdo::Result<OwnedValue> {
        self.tree
            .lock()
            .unwrap()
            .props(id)
            .and_then(|mut p| p.remove(&name))
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("no property {name} on {id}")))
    }

    fn event(&self, id: i32, event_id: String, _data: Value<'_>, _timestamp: u32) {
        if event_id == "clicked" {
            let action = self.tree.lock().unwrap().action(id).map(str::to_owned);
            if let Some(action) = action {
                (self.on_activate)(action);
            }
        }
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        let mut unknown = Vec::new();
        for (id, event_id, data, ts) in events {
            let known = id == 0 || self.tree.lock().unwrap().entry(id).is_some();
            if known {
                // Forward the real event data rather than a synthetic zero.
                let value = Value::from(data);
                self.event(id, event_id, value, ts);
            } else {
                unknown.push(id);
            }
        }
        unknown
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

/// `"&Open"` -> `"_Open"`, literal `_` -> `"__"` (dbusmenu mnemonic syntax).
fn to_dbus_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '_' => out.push_str("__"),
            '&' if chars.peek() == Some(&'&') => {
                chars.next();
                out.push('&');
            }
            '&' => out.push('_'),
            c => out.push(c),
        }
    }
    out
}

/// `"Ctrl+Shift+S"` -> `[["Control", "Shift", "S"]]`
fn parse_shortcut(shortcut: &str) -> Vec<Vec<String>> {
    let combo: Vec<String> = shortcut
        .split('+')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| match t.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Control".to_string(),
            "shift" => "Shift".to_string(),
            "alt" | "option" => "Alt".to_string(),
            "super" | "meta" | "win" | "cmd" => "Super".to_string(),
            "esc" | "escape" => "Escape".to_string(),
            "tab" => "Tab".to_string(),
            "backspace" => "BackSpace".to_string(),
            "del" | "delete" => "Delete".to_string(),
            "ins" | "insert" => "Insert".to_string(),
            "ret" | "return" | "enter" => "Return".to_string(),
            "pageup" | "pgup" => "Page_Up".to_string(),
            "pagedown" | "pgdown" => "Page_Down".to_string(),
            "space" => "space".to_string(),
            "-" | "minus" => "minus".to_string(),
            "=" | "equal" | "plus" => "plus".to_string(),
            "," | "comma" => "comma".to_string(),
            "." | "period" => "period".to_string(),
            "/" | "slash" => "slash".to_string(),
            _ if t.chars().count() == 1 => t.to_uppercase(),
            _ => {
                let mut cs = t.chars();
                cs.next()
                    .map(|f| f.to_uppercase().collect::<String>() + cs.as_str())
                    .unwrap_or_default()
            }
        })
        .collect();
    if combo.is_empty() {
        Vec::new()
    } else {
        vec![combo]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use zbus::zvariant::Structure;

    fn sample() -> Menu {
        Menu::new()
            .menu(
                "&File",
                [
                    Item::new("file.open", "Open").shortcut("Ctrl+Shift+O"),
                    Item::separator(),
                    Item::submenu("Recent", [Item::new("recent.1", "a.txt")]),
                    Item::new("file.quit", "Quit"),
                ],
            )
            .menu(
                "Edit",
                [
                    Item::new("edit.copy", "Copy").enabled(false),
                    Item::new("edit.wrap", "Wrap").checked(true),
                ],
            )
    }

    async fn call<B: Serialize + zbus::zvariant::DynamicType>(
        client: &zbus::Connection,
        name: &str,
        method: &str,
        body: &B,
    ) -> zbus::Message {
        client
            .call_method(Some(name), "/MenuBar/1", Some(IFACE), method, body)
            .await
            .unwrap()
    }

    #[test]
    fn dbus_roundtrip() {
        let clicks = Arc::new(Mutex::new(Vec::<String>::new()));
        let count = Arc::new(AtomicUsize::new(0));
        let (c2, n2) = (clicks.clone(), count.clone());
        let mut tree = Tree::default();
        tree.replace(&sample());
        let service = Service {
            tree: Arc::new(Mutex::new(tree)),
            on_activate: Arc::new(move |id| {
                n2.fetch_add(1, Ordering::SeqCst);
                c2.lock().unwrap().push(id);
            }),
        };
        zbus::block_on(async {
            let server = zbus::Connection::session().await.unwrap();
            server
                .object_server()
                .at("/MenuBar/1", service)
                .await
                .unwrap();
            let name = server.unique_name().unwrap().to_string();
            let client = zbus::Connection::session().await.unwrap();
            let reply = call(
                &client,
                &name,
                "GetLayout",
                &((0i32, -1i32, Vec::<String>::new())),
            )
            .await;
            let (rev, root): (u32, Layout) = reply.body().deserialize().unwrap();
            assert_eq!(rev, 1);
            assert_eq!(root.id, 0);
            let top: Vec<Structure> = root
                .children
                .iter()
                .map(|c| Structure::try_from(c.clone()).unwrap())
                .collect();
            assert_eq!(top.len(), 2, "two top-level menus");
            assert!(matches!(top[0].fields()[0], Value::I32(1)));
            assert!(matches!(top[1].fields()[0], Value::I32(7)));
            for (id, expect) in [
                (2, "file.open"),
                (5, "recent.1"),
                (6, "file.quit"),
                (9, "edit.wrap"),
            ] {
                call(
                    &client,
                    &name,
                    "Event",
                    &((id, "clicked", Value::from(0i32), 0u32)),
                )
                .await;
                let _ = expect;
            }
            call(
                &client,
                &name,
                "Event",
                &((8i32, "clicked", Value::from(0i32), 0u32)),
            )
            .await;
            call(
                &client,
                &name,
                "Event",
                &((99i32, "clicked", Value::from(0i32), 0u32)),
            )
            .await;
            let reply = call(
                &client,
                &name,
                "GetLayout",
                &((7i32, 1i32, Vec::<String>::new())),
            )
            .await;
            let (_, sec): (u32, Layout) = reply.body().deserialize().unwrap();
            assert_eq!(sec.id, 7);
            assert_eq!(sec.children.len(), 2);
            let reply = call(
                &client,
                &name,
                "GetGroupProperties",
                &((vec![2i32, 3, 9], Vec::<String>::new())),
            )
            .await;
            let props: Vec<(i32, HashMap<String, OwnedValue>)> =
                reply.body().deserialize().unwrap();
            assert_eq!(props.len(), 3);
            assert!(props[1].1.contains_key("type")); // separator
            assert!(props[2].1.contains_key("toggle-state"));
        });
        assert_eq!(count.load(Ordering::SeqCst), 4);
        assert_eq!(
            *clicks.lock().unwrap(),
            ["file.open", "recent.1", "file.quit", "edit.wrap"]
        );
    }

    #[test]
    fn labels_and_shortcuts() {
        assert_eq!(to_dbus_label("&Open_all && more"), "_Open__all & more");
        assert_eq!(
            parse_shortcut("Ctrl+Shift+s"),
            vec![vec!["Control", "Shift", "S"]]
        );
        assert_eq!(parse_shortcut("Del"), vec![vec!["Delete"]]);
        assert!(parse_shortcut("").is_empty());
    }
}