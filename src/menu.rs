//! The menu description you hand to [`GlobalMenu`](crate::GlobalMenu).

/// A whole menu bar: a list of top-level menus ("File", "Edit", ...).
#[derive(Clone, Debug, Default)]
pub struct Menu {
    pub(crate) top: Vec<Item>,
}

impl Menu {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a top-level menu such as "File" with its items.
    pub fn menu(mut self, title: impl Into<String>, items: impl IntoIterator<Item = Item>) -> Self {
        self.top.push(Item::submenu(title, items));
        self
    }

    /// Flattens top-level menus into plain data for an app's custom in-window fallback UI.
    pub fn flatten(&self) -> Vec<FlatMenu> {
        self.top
            .iter()
            .map(|top| FlatMenu {
                title: strip_mnemonic(&top.label),
                items: flatten_items(&top.children, ""),
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Kind {
    Action(String),
    Separator,
    Submenu,
}

/// One entry of a menu: an action, a separator, or a nested submenu.
#[derive(Clone, Debug)]
pub struct Item {
    pub(crate) kind: Kind,
    pub(crate) label: String,
    pub(crate) shortcut: String,
    pub(crate) enabled: bool,
    pub(crate) checked: Option<bool>,
    pub(crate) children: Vec<Item>,
}

impl Item {
    /// A clickable entry. `id` is what your activation callback receives.
    ///
    /// In `label`, write `&` before a letter to mark the mnemonic (`"&Open"`).
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            kind: Kind::Action(id.into()),
            label: label.into(),
            shortcut: String::new(),
            enabled: true,
            checked: None,
            children: Vec::new(),
        }
    }

    pub fn separator() -> Self {
        Self {
            kind: Kind::Separator,
            ..Self::new("", "")
        }
    }

    /// A nested menu, e.g. "Open Recent".
    pub fn submenu(label: impl Into<String>, items: impl IntoIterator<Item = Item>) -> Self {
        Self {
            kind: Kind::Submenu,
            children: items.into_iter().collect(),
            ..Self::new("", label)
        }
    }

    /// Shortcut text such as `"Ctrl+Shift+S"`.
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = shortcut.into();
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Shows a check mark (`true`) or an empty check box (`false`).
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }
}

/// Plain-data representation of a menu item for custom fallback UIs.
#[derive(Clone, Debug)]
pub struct FlatItem {
    pub id: String,
    pub label: String,
    pub shortcut: String,
    pub enabled: bool,
    pub is_separator: bool,
    /// `-1` = not checkable, `0` = unchecked, `1` = checked
    pub checked: i32,
    /// Non-empty if the fallback UI prefers rendering nested submenus hierarchically.
    pub children: Vec<FlatItem>,
}

/// Plain-data representation of a top-level menu for custom fallback UIs.
#[derive(Clone, Debug)]
pub struct FlatMenu {
    pub title: String,
    pub items: Vec<FlatItem>,
}

fn flatten_items(items: &[Item], prefix: &str) -> Vec<FlatItem> {
    let mut out = Vec::new();
    for item in items {
        match &item.kind {
            Kind::Separator => out.push(FlatItem {
                id: String::new(),
                label: String::new(),
                shortcut: String::new(),
                enabled: false,
                is_separator: true,
                checked: -1,
                children: Vec::new(),
            }),
            Kind::Action(id) => out.push(FlatItem {
                id: id.clone(),
                label: format!("{prefix}{}", strip_mnemonic(&item.label)),
                shortcut: item.shortcut.clone(),
                enabled: item.enabled,
                is_separator: false,
                checked: match item.checked {
                    None => -1,
                    Some(false) => 0,
                    Some(true) => 1,
                },
                children: Vec::new(),
            }),
            Kind::Submenu => {
                let clean = strip_mnemonic(&item.label);
                let next_prefix = format!("{prefix}{clean} ▸ ");
                // Emit flattened items for flat UIs while also preserving hierarchy if needed
                out.extend(flatten_items(&item.children, &next_prefix));
            }
        }
    }
    out
}

pub(crate) fn strip_mnemonic(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                chars.next();
                out.push('&');
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_mnemonic() {
        assert_eq!(strip_mnemonic("&File"), "File");
        assert_eq!(strip_mnemonic("Save && &Exit"), "Save & Exit");
    }

    #[test]
    fn test_flatten_menu() {
        let menu = Menu::new().menu(
            "&File",
            [
                Item::new("open", "&Open").shortcut("Ctrl+O"),
                Item::separator(),
                Item::submenu("Recent", [Item::new("r1", "doc.txt")]),
            ],
        );
        let flat = menu.flatten();
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].title, "File");
        assert_eq!(flat[0].items.len(), 3);
        assert_eq!(flat[0].items[0].label, "Open");
        assert!(flat[0].items[1].is_separator);
        assert_eq!(flat[0].items[2].label, "Recent ▸ doc.txt");
    }
}
