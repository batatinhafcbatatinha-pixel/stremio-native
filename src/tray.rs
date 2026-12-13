//! The tray icon: show the window, keep it on top, quit. On Linux the
//! tray needs GTK's main loop, which this app does not run, so there is
//! none there (the window and its taskbar entry do the same).

pub enum Action {
    Show,
    OnTop(bool),
    Quit,
}

#[cfg(not(target_os = "linux"))]
pub struct Tray {
    _icon: tray_icon::TrayIcon,
    show: tray_icon::menu::MenuId,
    quit: tray_icon::menu::MenuId,
    top: tray_icon::menu::CheckMenuItem,
}

#[cfg(not(target_os = "linux"))]
impl Tray {
    pub fn new() -> Option<Tray> {
        use tray_icon::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
        let menu = Menu::new();
        let show = MenuItem::new("Mostrar o Stremio", true, None);
        let top = CheckMenuItem::new("Sempre por cima", true, false, None);
        let quit = MenuItem::new("Sair", true, None);
        let _ = menu.append_items(&[&show, &top, &PredefinedMenuItem::separator(), &quit]);
        let icon = image::load_from_memory(include_bytes!("../images/icon.png")).ok().map(|i| i.resize(32, 32, image::imageops::FilterType::Triangle).to_rgba8());
        let icon = icon.and_then(|i| tray_icon::Icon::from_rgba(i.to_vec(), i.width(), i.height()).ok());
        let mut builder = tray_icon::TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("Stremio");
        if let Some(icon) = icon {
            builder = builder.with_icon(icon);
        }
        match builder.build() {
            Ok(icon) => Some(Tray { _icon: icon, show: show.id().clone(), quit: quit.id().clone(), top }),
            Err(e) => {
                crate::settings::log(format!("tray: {e}"));
                None
            }
        }
    }

    /// What was chosen in the menu since the last call.
    pub fn actions(&self) -> Vec<Action> {
        let mut actions = Vec::new();
        while let Ok(event) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            if event.id == self.show {
                actions.push(Action::Show);
            } else if event.id == self.quit {
                actions.push(Action::Quit);
            } else if event.id == *self.top.id() {
                actions.push(Action::OnTop(self.top.is_checked()));
            }
        }
        while tray_icon::TrayIconEvent::receiver().try_recv().is_ok() {}
        actions
    }
}

#[cfg(target_os = "linux")]
pub struct Tray;

#[cfg(target_os = "linux")]
impl Tray {
    pub fn new() -> Option<Tray> {
        None
    }

    pub fn actions(&self) -> Vec<Action> {
        Vec::new()
    }
}
