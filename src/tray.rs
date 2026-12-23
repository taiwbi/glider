use async_channel::Sender;
use gettextrs::gettext;
use ksni::menu::StandardItem;
use ksni::MenuItem;
use ksni::Tray;

use crate::config;

/// Requests sent from the tray icon to the application.
#[derive(Debug, Clone, Copy)]
pub(crate) enum TrayEvent {
    /// Show the main window.
    Show,
    /// Quit the application.
    Quit,
}

/// Handle of the running tray service (it needs a `Debug` impl for the application struct).
pub(crate) struct TrayHandle(pub(crate) ksni::Handle<GliderTray>);

impl std::fmt::Debug for TrayHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TrayHandle")
    }
}

/// The status notifier (tray) icon of the application.
pub(crate) struct GliderTray {
    sender: Sender<TrayEvent>,
}

impl GliderTray {
    pub(crate) fn new(sender: Sender<TrayEvent>) -> Self {
        Self { sender }
    }
}

impl Tray for GliderTray {
    fn id(&self) -> String {
        config::APP_ID.to_owned()
    }

    fn title(&self) -> String {
        "Glider".to_owned()
    }

    fn icon_name(&self) -> String {
        config::APP_ID.to_owned()
    }

    // Left click on the icon
    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.sender.try_send(TrayEvent::Show);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: gettext("Open Glider"),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.sender.try_send(TrayEvent::Show);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: gettext("Quit"),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.sender.try_send(TrayEvent::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}
