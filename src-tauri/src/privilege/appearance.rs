//! Style only GTK message dialogs inside Nabla. Neither the system agent nor
//! other desktop applications inherit this process-local provider.
use gtk::prelude::CssProviderExt;
use std::cell::RefCell;

thread_local! {
    // GTK objects belong to the desktop thread. Repeated settings saves must
    // not accumulate providers (or reparse the same CSS on every save).
    static CURRENT: RefCell<Option<(&'static str, gtk::CssProvider)>> = const { RefCell::new(None) };
}

pub(crate) fn apply(app: &tauri::AppHandle, theme: &str) {
    let path = match theme {
        "dark" => Some("/usr/share/nabla/auth/dialog-dark.css"),
        "light" => Some("/usr/share/nabla/auth/dialog-light.css"),
        _ => None,
    };
    let _ = app.run_on_main_thread(move || {
        let Some(screen) = gtk::gdk::Screen::default() else {
            return;
        };
        CURRENT.with_borrow_mut(|current| {
            if current.as_ref().map(|(name, _)| *name) == path {
                return;
            }
            if let Some((_, old)) = current.take() {
                gtk::StyleContext::remove_provider_for_screen(&screen, &old);
            }
            // Non-Arch installs and system mode keep the stock GTK styling.
            let Some(path) = path else { return };
            let provider = gtk::CssProvider::new();
            if provider.load_from_path(path).is_ok() {
                gtk::StyleContext::add_provider_for_screen(
                    &screen,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
                *current = Some((path, provider));
            }
        });
    });
}
