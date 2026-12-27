//! Pigeon Notes for the GNOME desktop: reads and edits the Markdown notes folder that the Nextcloud
//! desktop client keeps in sync, laid out like the Android app (quick notes, pages, tags).

mod editor;
mod live;
mod settings;
mod update;
mod window;

use adw::prelude::*;
use gtk::{gdk, gio};

pub const APP_ID: &str = "ch.antoinette.PigeonNotes";

const CSS: &str = r#"
textview.live, textview.live text { background: transparent; }
.md-table { border: 1px solid alpha(currentColor, 0.15); border-radius: 6px; }
.md-table text { min-height: 20px; }
text.md-th { font-weight: bold; padding: 6px 12px; background: alpha(currentColor, 0.06); }
text.md-td { padding: 6px 12px; border-top: 1px solid alpha(currentColor, 0.1); }
.md-table text:focus-within { box-shadow: inset 0 0 0 1px alpha(@accent_color, 0.5); }
.table-frame .table-menu { opacity: 0; transition: opacity 150ms; }
.table-frame:hover .table-menu, .table-frame.active .table-menu { opacity: 1; }
.md-even { background: alpha(currentColor, 0.03); }
.sidebar-heading { margin: 12px 6px 2px 6px; }
.crumbs { padding: 0 6px; }
.source-editor { font-size: 1.0em; }
.find-bar { padding: 6px 12px; }
"#;

fn main() -> gtk::glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).flags(gio::ApplicationFlags::default()).build();
    app.connect_startup(|app| {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(
            &gdk::Display::default().expect("a display"),
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        app.set_accels_for_action("win.new-note", &["<Control>n"]);
        app.set_accels_for_action("win.find", &["<Control>f"]);
        app.set_accels_for_action("win.search-notes", &["<Control><Shift>f"]);
        app.set_accels_for_action("win.replace", &["<Control>h"]);
        app.set_accels_for_action("win.toggle-source", &["<Control>e", "<Control>slash"]);
        app.set_accels_for_action("win.toc", &["<Control><Shift>1", "<Control>exclam"]);
        app.set_accels_for_action("window.close", &["<Control>w"]);
        app.set_accels_for_action("app.quit", &["<Control>q"]);

        let quit = gio::SimpleAction::new("quit", None);
        let a = app.clone();
        quit.connect_activate(move |_, _| {
            for w in a.windows() {
                w.close();
            }
        });
        app.add_action(&quit);
        let about = gio::SimpleAction::new("about", None);
        let a = app.clone();
        about.connect_activate(move |_, _| {
            let dialog = adw::AboutDialog::builder()
                .application_name("Pigeon Notes")
                .application_icon(APP_ID)
                .version(update::version())
                .comments("Markdown notes in a Nextcloud-synced folder")
                .license_type(gtk::License::Custom)
                .build();
            dialog.present(a.active_window().as_ref());
        });
        app.add_action(&about);
    });
    app.connect_activate(|app| {
        if let Some(w) = app.active_window() {
            w.present();
            return;
        }
        let win = window::Window::new(app);
        win.window.present();
        // The window keeps itself alive through its signal handlers.
        std::mem::forget(win);
    });
    let code = app.run();
    // After an update: replace this process with the new build. By now the app has released its
    // D-Bus name, so the new one starts as the primary instance instead of handing over to us.
    if let Some(binary) = update::take_restart() {
        use std::os::unix::process::CommandExt;
        let err = std::process::Command::new(&binary).exec();
        eprintln!("couldn't restart into {}: {err}", binary.display());
    }
    code
}
