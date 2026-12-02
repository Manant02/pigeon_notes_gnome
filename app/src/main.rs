//! Pigeon Notes for the GNOME desktop: reads and edits the Markdown notes folder that the Nextcloud
//! desktop client keeps in sync, laid out like the Android app (quick notes, pages, tags).

mod blocks;
mod editor;
mod markup;
mod picture;
mod settings;
mod update;
mod window;

use adw::prelude::*;
use gtk::{gdk, gio};

pub const APP_ID: &str = "ch.antoinette.PigeonNotes";

const CSS: &str = r#"
.note { padding: 32px 24px 64px 24px; }
.heading-block { margin-top: 10px; }
.quote { border-left: 3px solid alpha(currentColor, 0.25); padding: 2px 0 2px 14px; }
.alert-note { border-left-color: @accent_color; }
.alert-tip { border-left-color: @success_color; }
.alert-important { border-left-color: #9141ac; }
.alert-warning { border-left-color: @warning_color; }
.alert-caution { border-left-color: @error_color; }
.alert-note .alert-title { color: @accent_color; }
.alert-tip .alert-title { color: @success_color; }
.alert-warning .alert-title { color: @warning_color; }
.alert-caution .alert-title { color: @error_color; }
.code-block { border-radius: 8px; }
.math-block { font-family: serif; font-style: italic; padding: 6px; }
.md-table { border: 1px solid alpha(currentColor, 0.15); border-radius: 6px; }
.md-th { font-weight: bold; padding: 6px 12px; background: alpha(currentColor, 0.06); }
.md-td { padding: 6px 12px; border-top: 1px solid alpha(currentColor, 0.1); }
.md-even { background: alpha(currentColor, 0.03); }
.sidebar-heading { margin: 12px 6px 2px 6px; }
.crumbs { padding: 0 6px; }
.source-editor { font-size: 1.0em; }
.block-editing { background: alpha(@accent_bg_color, 0.07); border-radius: 6px; padding: 4px 6px; margin: 0 -6px; }
.block-editing textview, .block-editing text { background: transparent; }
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
        app.set_accels_for_action("win.search", &["<Control>f"]);
        app.set_accels_for_action("win.toggle-source", &["<Control>e"]);
        app.set_accels_for_action("win.toc", &["<Control>t"]);
        app.set_accels_for_action("win.undo", &["<Control>z"]);
        app.set_accels_for_action("win.redo", &["<Control><Shift>z", "<Control>y"]);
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
