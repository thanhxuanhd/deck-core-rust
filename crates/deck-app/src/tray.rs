//! Tray menu (R2): restore a saved layout without opening the window.
//!
//! [`items`] decides what the menu shows and is tested on every OS. The
//! icon itself ([`Tray`]) exists on Windows and macOS; on Linux it needs
//! GTK and comes with the Linux backend.

use crate::model::Model;

/// What choosing a menu entry asks for. Without a tray (Linux) only tests
/// build menus, so some of this is unused there.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Restore the layout with this name.
    Restore(String),
    /// Show the window and bring it to the front.
    Show,
    Quit,
}

/// One line of the menu.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// A saved layout, ticked when the displays already match it. Disabled
    /// while a change awaits Keep or Revert.
    Layout {
        name: String,
        active: bool,
        enabled: bool,
    },
    /// Shown instead of layouts when none are saved.
    NoLayouts,
    Separator,
    Show,
    Quit,
}

impl Item {
    /// The action of a clickable item.
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    pub fn action(&self) -> Option<Action> {
        match self {
            Item::Layout { name, .. } => Some(Action::Restore(name.clone())),
            Item::Show => Some(Action::Show),
            Item::Quit => Some(Action::Quit),
            Item::NoLayouts | Item::Separator => None,
        }
    }
}

/// The menu for the model's current state.
pub fn items(model: &Model) -> Vec<Item> {
    let mut items: Vec<Item> = model
        .layouts()
        .iter()
        .map(|layout| Item::Layout {
            name: layout.name.clone(),
            active: model.layout_is_active(layout),
            enabled: !model.is_pending(),
        })
        .collect();
    if items.is_empty() {
        items.push(Item::NoLayouts);
    }
    items.extend([Item::Separator, Item::Show, Item::Quit]);
    items
}

#[cfg(any(windows, target_os = "macos"))]
pub use os::Tray;

/// Where there is no tray yet, nothing is added and nothing is chosen.
#[cfg(not(any(windows, target_os = "macos")))]
pub struct Tray;

#[cfg(not(any(windows, target_os = "macos")))]
impl Tray {
    pub fn new(_ctx: &eframe::egui::Context) -> Result<Self, String> {
        Err("no tray on this system yet".into())
    }

    pub fn show(&mut self, _items: Vec<Item>) {}

    pub fn actions(&self) -> Vec<Action> {
        Vec::new()
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod os {
    use std::sync::mpsc::{channel, Receiver};

    use eframe::egui;
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    use super::{Action, Item};

    /// Clicking the icon itself (Windows) shows the window.
    const ICON_CLICK: &str = "deck-icon-click";

    pub struct Tray {
        icon: TrayIcon,
        /// What the menu shows now, to rebuild it only when this changes.
        shown: Vec<Item>,
        /// Menu ids of `shown`'s clickable items.
        actions: Vec<(MenuId, Action)>,
        events: Receiver<MenuId>,
    }

    impl Tray {
        /// Adds the icon. Clicks wake `ctx`, so they are handled even while
        /// the window is hidden.
        pub fn new(ctx: &egui::Context) -> Result<Self, String> {
            let (send, events) = channel();
            let (menu_send, menu_ctx) = (send.clone(), ctx.clone());
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
                let _ = menu_send.send(event.id);
                menu_ctx.request_repaint();
            })));
            let icon_ctx = ctx.clone();
            TrayIconEvent::set_event_handler(Some(move |event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    let _ = send.send(MenuId::new(ICON_CLICK));
                    icon_ctx.request_repaint();
                }
            }));
            let icon = TrayIconBuilder::new()
                .with_tooltip("Deck: display layouts")
                .with_icon(icon()?)
                // Windows: left click opens the window, right click the
                // menu. macOS menus open on any click.
                .with_menu_on_left_click(!cfg!(windows))
                .build()
                .map_err(|e| format!("could not add the tray icon: {e}"))?;
            Ok(Self {
                icon,
                shown: Vec::new(),
                actions: Vec::new(),
                events,
            })
        }

        /// Shows `items`, rebuilding the menu only if they changed.
        pub fn show(&mut self, items: Vec<Item>) {
            if items == self.shown {
                return;
            }
            let menu = Menu::new();
            let mut actions = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let id = MenuId::new(format!("deck-{index}"));
                let added = match item {
                    Item::Layout {
                        name,
                        active,
                        enabled,
                    } => {
                        // A lone & would underline the next letter.
                        let text = name.replace('&', "&&");
                        menu.append(&CheckMenuItem::with_id(
                            id.clone(),
                            text,
                            *enabled,
                            *active,
                            None,
                        ))
                    }
                    Item::NoLayouts => {
                        menu.append(&MenuItem::new("No layouts saved yet", false, None))
                    }
                    Item::Separator => menu.append(&PredefinedMenuItem::separator()),
                    Item::Show => {
                        menu.append(&MenuItem::with_id(id.clone(), "Open Deck", true, None))
                    }
                    Item::Quit => menu.append(&MenuItem::with_id(id.clone(), "Quit", true, None)),
                };
                if let Err(error) = added {
                    eprintln!("deck: tray menu: {error}");
                }
                if let Some(action) = item.action() {
                    actions.push((id, action));
                }
            }
            self.icon.set_menu(Some(Box::new(menu)));
            self.shown = items;
            self.actions = actions;
        }

        /// Actions chosen since the last call, oldest first.
        pub fn actions(&self) -> Vec<Action> {
            self.events
                .try_iter()
                .filter_map(|id| {
                    if id.0 == ICON_CLICK {
                        return Some(Action::Show);
                    }
                    let found = self.actions.iter().find(|(known, _)| *known == id);
                    found.map(|(_, action)| action.clone())
                })
                .collect()
        }
    }

    /// A small monitor: a light frame around a blue screen, on a stand.
    fn icon() -> Result<Icon, String> {
        const SIZE: u32 = 32;
        let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
        for y in 0..SIZE {
            for x in 0..SIZE {
                let frame = (2..30).contains(&x) && (4..23).contains(&y);
                let screen = (4..28).contains(&x) && (6..21).contains(&y);
                let stand = ((14..18).contains(&x) && (23..27).contains(&y))
                    || ((9..23).contains(&x) && (27..29).contains(&y));
                let colour = if screen {
                    [0x3b, 0x82, 0xf6, 0xff]
                } else if frame || stand {
                    [0xe5, 0xe7, 0xeb, 0xff]
                } else {
                    [0, 0, 0, 0]
                };
                let at = ((y * SIZE + x) * 4) as usize;
                rgba[at..at + 4].copy_from_slice(&colour);
            }
        }
        Icon::from_rgba(rgba, SIZE, SIZE).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_layouts::Store;
    use deck_platform::MockBackend;

    fn model(test: &str) -> Model {
        let dir = std::env::temp_dir().join(format!("deck-tray-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::new(dir.join("layouts.json"));
        Model::with_store(Box::new(MockBackend::new()), Some(store))
    }

    fn layout_items(items: &[Item]) -> Vec<(String, bool, bool)> {
        items
            .iter()
            .filter_map(|item| match item {
                Item::Layout {
                    name,
                    active,
                    enabled,
                } => Some((name.clone(), *active, *enabled)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn without_layouts_the_menu_says_so() {
        let items = items(&model("empty"));
        assert_eq!(
            items,
            [Item::NoLayouts, Item::Separator, Item::Show, Item::Quit]
        );
        assert_eq!(items[0].action(), None);
    }

    #[test]
    fn the_matching_layout_is_ticked() {
        let mut m = model("ticked");
        m.layout_name = "Now".into();
        m.save_layout();
        let (id, _) = m.labels()[1].clone();
        m.select(&id);
        m.set_rotation(deck_core::Rotation::Deg90);
        m.apply();
        m.keep();
        m.layout_name = "Portrait".into();
        m.save_layout();

        let items = items(&m);
        assert_eq!(
            layout_items(&items),
            [("Now".into(), false, true), ("Portrait".into(), true, true)]
        );
        assert_eq!(items[0].action(), Some(Action::Restore("Now".into())));
    }

    #[test]
    fn layouts_are_disabled_while_confirming() {
        let mut m = model("pending");
        m.layout_name = "Now".into();
        m.save_layout();
        m.set_resolution((1800, 1169));
        m.apply();
        assert!(m.is_pending());
        assert_eq!(layout_items(&items(&m)), [("Now".into(), false, false)]);
    }
}
