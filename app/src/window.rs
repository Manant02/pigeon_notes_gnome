//! The main window: the tiers in the sidebar, the notes of the selected tier in the middle and the
//! open note on the right. The folder on disk is the truth: every change in it (from this app, the
//! Nextcloud client or another editor) is picked up by a file watcher and shown.

use crate::editor::Editor;
use crate::home::{self, Event, Home};
use crate::live::{self, LiveView};
use crate::manage::set_accent;
use crate::nextcloud::Nextcloud;
use crate::settings::Settings;
use crate::tiles;
use crate::update;
use adw::prelude::*;
use gtk::{gio, glib};
use pigeon_core::folder_tree::{self, TreeItem};
use pigeon_core::library::{Library, Note, Page, Structure};
use pigeon_core::markdown::{blocks as md, toc};
use pigeon_core::note_text;
use pigeon_core::page_prefs::PagePrefs;
use pigeon_core::paths::{self, ARCHIVE_DIR, PAGES_DIR, TAGS_DIR};
use pigeon_core::store::Store;
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// The body of a window action.
type WinAction = Box<dyn Fn(&Rc<Window>)>;

/// What is selected in the sidebar: the Home tab, or what the middle column shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Home,
    Quick,
    AllTagged,
    Untagged,
    Tag(String),
    /// A single page (`Pages/Name.md`): the list holds just it.
    Page(String),
    /// A page folder (`Pages/Name`); the folder on screen may be one inside it.
    Folder(String),
    Archive,
}

/// What activating a row of the note list does.
#[derive(Clone, Debug)]
enum RowAction {
    Open(String),
    Enter(String),
    None,
}

/// The note on the right.
struct OpenNote {
    path: String,
    /// The text as last read from or written to disk: a different text on disk means someone
    /// else changed the note.
    disk: String,
    /// Created by this app in this session and not closed yet: dropped when closed unchanged, and
    /// named after its title even inside a page folder.
    fresh: bool,
}

pub struct Window {
    pub window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    main_stack: gtk::Stack,
    /// The Home tab, or the list of notes with the open note beside it.
    content: gtk::Stack,
    home: Rc<Home>,
    outer: adw::NavigationSplitView,
    inner: adw::NavigationSplitView,
    sidebar: gtk::ListBox,
    sidebar_sources: RefCell<Vec<Option<Source>>>,
    list: gtk::ListBox,
    list_actions: RefCell<Vec<RowAction>>,
    list_title: adw::WindowTitle,
    list_page: adw::NavigationPage,
    crumbs: gtk::Box,
    search_bar: gtk::SearchBar,
    search: gtk::SearchEntry,
    note_page: adw::NavigationPage,
    note_title: adw::WindowTitle,
    note_stack: gtk::Stack,
    /// The note as it is meant to look, and editable.
    editor: Rc<Editor>,
    source_view: sourceview5::View,
    source_buffer: sourceview5::Buffer,
    source_toggle: gtk::ToggleButton,
    toc_list: gtk::ListBox,
    toc_popover: gtk::Popover,
    note_actions: Vec<gtk::Widget>,

    store: RefCell<Option<Store>>,
    library: RefCell<Library>,
    prefs: RefCell<PagePrefs>,
    source: RefCell<Source>,
    folder: RefCell<Option<String>>,
    expanded: RefCell<HashSet<String>>,
    watcher: RefCell<Option<notify::RecommendedWatcher>>,
    open: RefCell<Option<OpenNote>>,
    /// Set while the editor's text is replaced by the app, so that isn't taken for typing.
    loading: Cell<bool>,
    save_pending: RefCell<Option<glib::SourceId>>,
    /// Set while lists are rebuilt, so the selection changes that causes are ignored.
    rebuilding: Cell<bool>,
    /// Whether notes open in the Markdown editor: the reader's last choice. New notes always do.
    prefer_source: Cell<bool>,
    /// Set while the app itself flips the editor toggle.
    switching: Cell<bool>,
    /// Says when a newer build has been installed and offers to restart into it.
    banner: adw::Banner,
    pub(crate) sync_banner: adw::Banner,
    pub(crate) sidebar_title: adw::WindowTitle,
    pub(crate) cloud: Nextcloud,
    /// The newest build installed so far: this one, or one installed by an update while running.
    installed_build: Cell<u32>,
    /// Set while an update is checked for or installed, so two never run at once.
    updating: Cell<bool>,
    /// The binary of an update installed while running.
    restart_into: RefCell<Option<PathBuf>>,
}

impl Window {
    pub fn new(app: &adw::Application) -> Rc<Window> {
        // What calls back into the window, which exists only once its parts do.
        let back: Rc<RefCell<std::rc::Weak<Window>>> = Rc::default();

        // Sidebar: the tiers.
        let sidebar = gtk::ListBox::new();
        sidebar.add_css_class("navigation-sidebar");
        let sidebar_header = adw::HeaderBar::new();
        let menu = gio::Menu::new();
        menu.append(Some("New Note"), Some("win.new-note"));
        menu.append(Some("New Page…"), Some("win.new-page"));
        menu.append(Some("New Tag…"), Some("win.new-tag"));
        menu.append(Some("Preferences"), Some("win.preferences"));
        menu.append(Some("Check for Updates"), Some("win.check-updates"));
        menu.append(Some("About Pigeon Notes"), Some("app.about"));
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .tooltip_text("Main Menu")
            .build();
        sidebar_header.pack_end(&menu_button);
        let sidebar_title = adw::WindowTitle::new("Pigeon Notes", "");
        sidebar_header.set_title_widget(Some(&sidebar_title));
        let sidebar_view = adw::ToolbarView::new();
        sidebar_view.add_top_bar(&sidebar_header);
        sidebar_view.set_content(Some(&scrolled(&sidebar)));
        let sidebar_page = adw::NavigationPage::new(&sidebar_view, "Pigeon Notes");

        // Middle: the notes of a tier.
        let list = gtk::ListBox::new();
        list.add_css_class("navigation-sidebar");
        list.add_css_class("note-list");
        let list_title = adw::WindowTitle::new("", "");
        let list_header = adw::HeaderBar::new();
        list_header.set_title_widget(Some(&list_title));
        let new_button = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("New Note")
            .action_name("win.new-note")
            .build();
        list_header.pack_start(&new_button);
        let search_button =
            gtk::ToggleButton::builder().icon_name("system-search-symbolic").tooltip_text("Search").build();
        list_header.pack_end(&search_button);
        let search = gtk::SearchEntry::new();
        search.set_hexpand(true);
        let search_bar = gtk::SearchBar::new();
        search_bar.set_child(Some(&search));
        search_bar.connect_entry(&search);
        search_bar.bind_property("search-mode-enabled", &search_button, "active").bidirectional().sync_create().build();
        let crumbs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        crumbs.add_css_class("crumbs");
        let list_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list_box.append(&crumbs);
        list_box.append(&scrolled(&list));
        let list_view = adw::ToolbarView::new();
        list_view.add_top_bar(&list_header);
        list_view.add_top_bar(&search_bar);
        list_view.set_content(Some(&list_box));
        let list_page = adw::NavigationPage::new(&list_view, "Notes");

        // Right: the note.
        let note_title = adw::WindowTitle::new("", "");
        let note_header = adw::HeaderBar::new();
        note_header.set_title_widget(Some(&note_title));
        let toc_list = gtk::ListBox::new();
        toc_list.add_css_class("navigation-sidebar");
        // On the list, as a scrolled window that never scrolls sideways ignores its minimum width.
        toc_list.set_width_request(260);
        let toc_scroll = gtk::ScrolledWindow::builder()
            .child(&toc_list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_height(500)
            .build();
        let toc_popover = gtk::Popover::new();
        toc_popover.set_child(Some(&toc_scroll));
        let toc_button = gtk::MenuButton::builder()
            .icon_name("view-list-bullet-symbolic")
            .tooltip_text("Contents")
            .popover(&toc_popover)
            .build();
        let source_toggle = gtk::ToggleButton::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text("Edit Markdown (Ctrl+E)")
            .build();
        let note_menu_button =
            gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text("Note Menu").build();
        // Made when it is opened: the tags and pages in it come and go.
        let b = back.clone();
        note_menu_button.set_create_popup_func(move |button| {
            if let Some(w) = b.borrow().upgrade() {
                button.set_menu_model(Some(&w.open_note_menu()));
            }
        });
        let format_button = gtk::MenuButton::builder()
            .icon_name("format-text-rich-symbolic")
            .menu_model(&LiveView::menu())
            .tooltip_text("Format and Insert")
            .build();
        note_header.pack_start(&format_button);
        note_header.pack_end(&note_menu_button);
        note_header.pack_end(&toc_button);
        note_header.pack_end(&source_toggle);

        let b = back.clone();
        let on_link: Rc<dyn Fn(&str)> = Rc::new(move |uri: &str| {
            if let Some(w) = b.borrow().upgrade() {
                w.follow_link(uri);
            }
        });
        let b = back.clone();
        let on_changed: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(w) = b.borrow().upgrade() {
                w.editor_changed();
            }
        });
        let b = back.clone();
        let on_message: Rc<dyn Fn(&str)> = Rc::new(move |text: &str| {
            if let Some(w) = b.borrow().upgrade() {
                w.toast(text);
            }
        });
        let editor = Editor::new(on_link, on_changed, on_message);

        let source_buffer = sourceview5::Buffer::new(None);
        if let Some(md) = sourceview5::LanguageManager::default().language("markdown") {
            source_buffer.set_language(Some(&md));
        }
        source_buffer.set_style_scheme(live::scheme().as_ref());
        let source_view = sourceview5::View::with_buffer(&source_buffer);
        source_view.set_wrap_mode(gtk::WrapMode::WordChar);
        source_view.set_monospace(true);
        source_view.set_top_margin(24);
        source_view.set_bottom_margin(48);
        source_view.set_left_margin(24);
        source_view.set_right_margin(24);
        source_view.set_tab_width(4);
        source_view.set_insert_spaces_instead_of_tabs(true);
        source_view.set_auto_indent(true);
        source_view.add_css_class("source-editor");
        let source_clamp = adw::Clamp::builder().maximum_size(860).child(&source_view).build();
        let source_scroll = gtk::ScrolledWindow::builder()
            .child(&source_clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();

        let placeholder =
            adw::StatusPage::builder().icon_name("x-office-document-symbolic").title("No Note Open").build();
        let note_stack = gtk::Stack::new();
        note_stack.add_named(&placeholder, Some("none"));
        note_stack.add_named(&editor.widget, Some("rendered"));
        note_stack.add_named(&source_scroll, Some("source"));
        let note_view = adw::ToolbarView::new();
        note_view.add_top_bar(&note_header);
        note_view.set_content(Some(&note_stack));
        let note_page = adw::NavigationPage::new(&note_view, "Note");

        let inner = adw::NavigationSplitView::new();
        inner.set_sidebar(Some(&list_page));
        inner.set_content(Some(&note_page));
        inner.set_min_sidebar_width(260.0);
        inner.set_max_sidebar_width(400.0);
        inner.set_sidebar_width_fraction(0.38);
        let b = back.clone();
        let home = Home::new(Rc::new(move |event| {
            if let Some(w) = b.borrow().upgrade() {
                w.home_event(event);
            }
        }));
        let content = gtk::Stack::new();
        content.add_named(&home.widget, Some("home"));
        content.add_named(&inner, Some("notes"));
        let inner_page = adw::NavigationPage::new(&content, "Notes");
        let outer = adw::NavigationSplitView::new();
        outer.set_sidebar(Some(&sidebar_page));
        outer.set_content(Some(&inner_page));
        outer.set_min_sidebar_width(200.0);
        outer.set_max_sidebar_width(260.0);

        // Before a notes folder is chosen.
        let choose = gtk::Button::builder()
            .label("Choose Folder…")
            .halign(gtk::Align::Center)
            .action_name("win.choose-folder")
            .build();
        choose.add_css_class("pill");
        choose.add_css_class("suggested-action");
        let sign_in = gtk::Button::builder()
            .label("Sync with Nextcloud…")
            .halign(gtk::Align::Center)
            .action_name("win.preferences")
            .build();
        sign_in.add_css_class("pill");
        let start = gtk::Box::new(gtk::Orientation::Vertical, 12);
        start.append(&choose);
        start.append(&sign_in);
        let welcome = adw::StatusPage::builder()
            .icon_name("folder-documents-symbolic")
            .title("Where Are Your Notes?")
            .description("Choose the Notes folder that the Nextcloud desktop client keeps in sync, for example ~/Nextcloud/Notes. Without that client, Pigeon Notes can sync the notes itself.")
            .child(&start)
            .build();
        let welcome_view = adw::ToolbarView::new();
        welcome_view.add_top_bar(&adw::HeaderBar::new());
        welcome_view.set_content(Some(&welcome));

        let main_stack = gtk::Stack::new();
        main_stack.add_named(&welcome_view, Some("welcome"));
        main_stack.add_named(&outer, Some("notes"));
        let banner = adw::Banner::new("");
        let whole = gtk::Box::new(gtk::Orientation::Vertical, 0);
        whole.append(&banner);
        let sync_banner = adw::Banner::new("");
        whole.append(&sync_banner);
        whole.append(&main_stack);
        main_stack.set_vexpand(true);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&whole));

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Pigeon Notes")
            .default_width(1280)
            .default_height(820)
            .width_request(360)
            .height_request(300)
            .content(&toasts)
            .build();
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 900sp").unwrap());
        narrow.add_setter(&inner, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(narrow);
        let phone = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 560sp").unwrap());
        phone.add_setter(&inner, "collapsed", Some(&true.to_value()));
        phone.add_setter(&outer, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(phone);

        let win = Rc::new(Window {
            window,
            toasts,
            main_stack,
            content,
            home,
            outer,
            inner,
            sidebar,
            sidebar_sources: RefCell::default(),
            list,
            list_actions: RefCell::default(),
            list_title,
            list_page,
            crumbs,
            search_bar,
            search,
            note_page,
            note_title,
            note_stack,
            editor,
            source_view,
            source_buffer,
            source_toggle,
            toc_list,
            toc_popover,
            note_actions: vec![toc_button.upcast(), note_menu_button.upcast(), format_button.upcast()],
            store: RefCell::default(),
            library: RefCell::default(),
            prefs: RefCell::default(),
            source: RefCell::new(Source::Home),
            folder: RefCell::default(),
            expanded: RefCell::default(),
            watcher: RefCell::default(),
            open: RefCell::default(),
            loading: Cell::new(false),
            save_pending: RefCell::default(),
            rebuilding: Cell::new(false),
            prefer_source: Cell::new(false),
            switching: Cell::new(false),
            banner,
            sync_banner,
            sidebar_title,
            cloud: Nextcloud::default(),
            installed_build: Cell::new(update::build()),
            updating: Cell::new(false),
            restart_into: RefCell::default(),
        });
        *back.borrow_mut() = Rc::downgrade(&win);
        win.connect_signals();
        win.add_actions();
        win.add_manage_actions();
        win.show_note_widgets(false);

        let settings = Settings::load();
        if let Some(dir) = settings.notes_dir.filter(|d| d.is_dir()).or_else(Settings::guess_notes_dir) {
            win.set_notes_dir(dir);
        }
        win.start_update_checks();
        win.start_nextcloud();
        win
    }

    fn connect_signals(self: &Rc<Self>) {
        let w = self.clone();
        self.sidebar.connect_row_selected(move |_, row| {
            if w.rebuilding.get() {
                return;
            }
            let Some(row) = row else { return };
            let source = w.sidebar_sources.borrow().get(row.index() as usize).cloned().flatten();
            if let Some(source) = source {
                w.select_source(source);
            }
        });
        let w = self.clone();
        self.sidebar.connect_row_activated(move |_, _| w.outer.set_show_content(true));

        let w = self.clone();
        self.list.connect_row_activated(move |_, row| {
            let action = w.list_actions.borrow().get(row.index() as usize).cloned();
            match action {
                Some(RowAction::Open(path)) => w.open_note(&path, false),
                Some(RowAction::Enter(folder)) => {
                    *w.folder.borrow_mut() = Some(folder);
                    w.search_bar.set_search_mode(false);
                    w.rebuild_list();
                }
                _ => {}
            }
        });

        let w = self.clone();
        self.search.connect_search_changed(move |_| w.rebuild_list());
        let w = self.clone();
        self.search_bar.connect_search_mode_enabled_notify(move |bar| {
            if !bar.is_search_mode() {
                w.search.set_text("");
            }
        });

        let w = self.clone();
        self.source_toggle.connect_toggled(move |t| {
            // When the app flips the toggle (opening a note), it shows the right editor itself:
            // switching here would take the text of the editor that isn't loaded yet.
            if !w.switching.get() {
                w.prefer_source.set(t.is_active());
                w.set_source_mode(t.is_active());
            }
        });
        let w = self.clone();
        self.banner.connect_button_clicked(move |_| w.restart());

        let w = self.clone();
        self.source_buffer.connect_changed(move |_| {
            if !w.loading.get() {
                w.schedule_save();
            }
        });

        let w = self.clone();
        self.toc_list.connect_row_activated(move |_, row| {
            w.toc_popover.popdown();
            if let Some(index) = row.widget_name().as_str().strip_prefix("block-").and_then(|i| i.parse().ok()) {
                w.scroll_to_block(index);
            }
        });

        let buffers = self.source_buffer.clone();
        adw::StyleManager::default().connect_dark_notify(move |_| buffers.set_style_scheme(live::scheme().as_ref()));

        let h = self.home.clone();
        self.window.connect_current_breakpoint_notify(move |w| h.set_narrow(w.current_breakpoint().is_some()));

        let w = self.clone();
        self.window.connect_close_request(move |_| {
            w.close_note();
            // A new build is to start at once; it syncs then.
            if w.restart_into.borrow().is_some() || w.may_close() {
                glib::Propagation::Proceed
            } else {
                glib::Propagation::Stop
            }
        });
    }

    fn add_actions(self: &Rc<Self>) {
        let action = |name: &str, f: WinAction| {
            let a = gio::SimpleAction::new(name, None);
            let w = self.clone();
            a.connect_activate(move |_, _| f(&w));
            self.window.add_action(&a);
        };
        let format = gio::SimpleAction::new("format", Some(glib::VariantTy::STRING));
        let w = self.clone();
        format.connect_activate(move |_, name| {
            if w.open.borrow().is_some()
                && !w.source_toggle.is_active()
                && let Some(name) = name.and_then(|n| n.str())
            {
                w.editor.command(name);
            }
        });
        self.window.add_action(&format);
        action("preferences", Box::new(|w| w.show_preferences()));
        action("choose-folder", Box::new(|w| w.choose_folder()));
        action("new-note", Box::new(|w| w.new_note()));
        action("new-page", Box::new(|w| w.new_page()));
        action("new-tag", Box::new(|w| w.new_folder(TAGS_DIR, None)));
        action("home", Box::new(|w| w.set_source(Source::Home)));
        action(
            "delete-note",
            Box::new(|w| {
                if let Some(path) = w.open_path() {
                    w.ask_delete(&path);
                }
            }),
        );
        action(
            "toggle-source",
            Box::new(|w| {
                if w.open.borrow().is_some() {
                    w.source_toggle.set_active(!w.source_toggle.is_active());
                }
            }),
        );
        action("search-notes", Box::new(|w| w.search_notes()));
        // In the note when that has the focus, else in the list of notes.
        action(
            "find",
            Box::new(|w| {
                if !w.source_toggle.is_active() && w.editor.is_active() {
                    w.editor.find(false);
                } else {
                    w.search_notes();
                }
            }),
        );
        action(
            "replace",
            Box::new(|w| {
                if w.open.borrow().is_some() && !w.source_toggle.is_active() {
                    w.editor.find(true);
                }
            }),
        );
        action(
            "open-external",
            Box::new(|w| {
                if let Some(file) = w.open_file() {
                    gtk::FileLauncher::new(Some(&gio::File::for_path(file))).launch(
                        Some(&w.window),
                        gio::Cancellable::NONE,
                        |_| {},
                    );
                }
            }),
        );
        action(
            "show-in-files",
            Box::new(|w| {
                if let Some(file) = w.open_file() {
                    gtk::FileLauncher::new(Some(&gio::File::for_path(file))).open_containing_folder(
                        Some(&w.window),
                        gio::Cancellable::NONE,
                        |_| {},
                    );
                }
            }),
        );
        action("check-updates", Box::new(|w| w.check_for_update(true)));
        action(
            "toc",
            Box::new(|w| {
                if w.open.borrow().is_some() {
                    w.toc_popover.popup();
                }
            }),
        );
    }

    fn search_notes(&self) {
        if self.source() == Source::Home {
            self.home.start_search();
            return;
        }
        self.search_bar.set_search_mode(true);
        self.search.grab_focus();
    }

    // ---- The notes folder --------------------------------------------------------------------

    pub(crate) fn choose_folder(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder().title("Choose the Notes Folder").modal(true).build();
        if let Some(dir) = self.store.borrow().as_ref().map(|s| s.root.clone()).or_else(Settings::guess_notes_dir) {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        let w = self.clone();
        dialog.select_folder(Some(&self.window), gio::Cancellable::NONE, move |res| {
            if let Some(dir) = res.ok().and_then(|f| f.path()) {
                let mut settings = Settings::load();
                settings.notes_dir = Some(dir.clone());
                settings.save();
                w.set_notes_dir(dir);
            }
        });
    }

    pub(crate) fn set_notes_dir(self: &Rc<Self>, dir: PathBuf) {
        self.close_note();
        *self.store.borrow_mut() = Some(Store::new(&dir, trash));
        *self.library.borrow_mut() = Library::default();
        self.watch(&dir);
        self.main_stack.set_visible_child_name("notes");
        self.refresh();
        self.set_source(Source::Home);
        // On a narrow window: Home itself, not the sidebar.
        self.outer.set_show_content(true);
    }

    /// Watches the notes folder and refreshes shortly after anything in it changes.
    fn watch(self: &Rc<Self>, dir: &Path) {
        use notify::Watcher;
        let (tx, rx) = async_channel::unbounded::<()>();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res {
                // Our own temporary files and the Nextcloud client's bookkeeping don't count.
                let relevant = event
                    .paths
                    .iter()
                    .any(|p| !p.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')));
                if relevant && !matches!(event.kind, notify::EventKind::Access(_)) {
                    let _ = tx.send_blocking(());
                }
            }
        });
        let watcher = match watcher.and_then(|mut w| w.watch(dir, notify::RecursiveMode::Recursive).map(|_| w)) {
            Ok(w) => Some(w),
            Err(e) => {
                self.toast(&format!("Changes made elsewhere won't show until restart: {e}"));
                None
            }
        };
        *self.watcher.borrow_mut() = watcher;
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while rx.recv().await.is_ok() {
                // Changes come in bursts (a sync, a save); wait for the burst to end.
                glib::timeout_future(Duration::from_millis(250)).await;
                while rx.try_recv().is_ok() {}
                let Some(w) = w.upgrade() else { break };
                w.refresh();
                w.request_sync(4);
            }
        });
    }

    /// Reads the folder again and updates everything shown.
    pub(crate) fn refresh(self: &Rc<Self>) {
        let Some(root) = self.store.borrow().as_ref().map(|s| s.root.clone()) else { return };
        let scanned = {
            let previous = self.library.borrow();
            Library::scan(&root, Some(&previous))
        };
        match scanned {
            Ok(lib) => *self.library.borrow_mut() = lib,
            Err(e) => {
                self.toast(&format!("Can't read the notes folder: {e}"));
                return;
            }
        }
        if let Some(store) = self.store() {
            *self.prefs.borrow_mut() = PagePrefs::load(&store);
        }
        self.rebuild_sidebar();
        self.rebuild_list();
        self.home.update(self.structure(), self.prefs(), self.library.borrow().notes.clone());
        self.reload_open_note();
    }

    // ---- What the other parts of the window need -------------------------------------------------

    pub(crate) fn store(&self) -> Option<Store> {
        self.store.borrow().clone()
    }

    pub(crate) fn library(&self) -> std::cell::Ref<'_, Library> {
        self.library.borrow()
    }

    pub(crate) fn prefs(&self) -> PagePrefs {
        self.prefs.borrow().clone()
    }

    /// The tiers, the pages in the order chosen for them.
    pub(crate) fn structure(&self) -> Structure {
        let mut s = self.library.borrow().structure();
        self.prefs.borrow().sort(&mut s.pages);
        s
    }

    pub(crate) fn source(&self) -> Source {
        self.source.borrow().clone()
    }

    pub(crate) fn open_path(&self) -> Option<String> {
        self.open.borrow().as_ref().map(|o| o.path.clone())
    }

    /// Closes the open note without tidying up its name, before it is deleted.
    pub(crate) fn let_go_of_note(self: &Rc<Self>) {
        self.save_now();
        self.open.borrow_mut().take();
        self.show_note_widgets(false);
    }

    /// Where a note belongs in the sidebar.
    fn source_of(path: &str) -> Source {
        let parent = paths::parent(path);
        if parent == PAGES_DIR {
            return Source::Page(path.to_string());
        }
        if parent == ARCHIVE_DIR {
            return Source::Archive;
        }
        if parent == TAGS_DIR {
            return Source::Untagged;
        }
        if let Some(tag) = paths::tag_of(path) {
            return Source::Tag(tag.to_string());
        }
        match parent.strip_prefix(&format!("{PAGES_DIR}/")) {
            Some(inside) => Source::Folder(format!("{PAGES_DIR}/{}", inside.split('/').next().unwrap_or(inside))),
            None => Source::Quick,
        }
    }

    /// Opens a note along with the list it is in.
    pub(crate) fn open_from(self: &Rc<Self>, path: &str) {
        self.set_source(Self::source_of(path));
        if let Source::Folder(_) = self.source() {
            *self.folder.borrow_mut() = Some(paths::parent(path).to_string());
            self.rebuild_list();
        }
        self.open_note(path, false);
        self.outer.set_show_content(true);
        self.editor.focus(false);
    }

    pub(crate) fn focus_end(&self) {
        self.editor.focus(true);
    }

    /// Selects a source as if it were clicked in the sidebar.
    pub(crate) fn set_source(self: &Rc<Self>, source: Source) {
        self.select_source(source);
        self.rebuild_sidebar();
    }

    /// After a folder got another name: keeps showing it.
    pub(crate) fn folder_renamed(&self, from: &str, to: &str) {
        let moved = |p: &str| match p.strip_prefix(from) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{to}{rest}"),
            _ => p.to_string(),
        };
        let source = match self.source() {
            Source::Folder(p) => Source::Folder(moved(&p)),
            Source::Tag(t) => Source::Tag(paths::name(&moved(&format!("{TAGS_DIR}/{t}"))).to_string()),
            s => s,
        };
        *self.source.borrow_mut() = source;
        let folder = self.folder.borrow().as_deref().map(moved);
        *self.folder.borrow_mut() = folder;
        let expanded = self.expanded.borrow().iter().map(|p| moved(p)).collect();
        *self.expanded.borrow_mut() = expanded;
    }

    fn home_event(self: &Rc<Self>, event: Event) {
        match event {
            Event::Open(path) => self.open_from(&path),
            Event::OpenFolder(path) => self.set_source(Source::Folder(path)),
            Event::NoteMenu(path, at, x, y) => self.show_menu(&self.note_menu(&path), &at, x, y),
            Event::PageMenu(path, at, x, y) => self.show_page_menu(&path, &at, x, y),
            Event::TagMenu(tag, at, x, y) => self.show_tag_menu(&tag, &at, x, y),
            Event::NewPage => self.new_page(),
            Event::NewTag => self.new_folder(TAGS_DIR, None),
            Event::PlacePage(page, before) => {
                let w = self.clone();
                // Rebuilds the tiles, one of which is still being dragged.
                glib::idle_add_local_once(move || w.place_page(&page, before.as_deref()));
            }
            Event::TagNote(path, tag) => {
                self.move_later(path, tag.map_or(TAGS_DIR.to_string(), |t| format!("{TAGS_DIR}/{t}")))
            }
        }
    }

    /// Moves a note that was dropped, once the drag is over.
    fn move_later(self: &Rc<Self>, path: String, to: String) {
        let w = self.clone();
        glib::idle_add_local_once(move || w.move_note(&path, &to));
    }

    // ---- Sidebar -----------------------------------------------------------------------------

    fn rebuild_sidebar(self: &Rc<Self>) {
        self.rebuilding.set(true);
        let focused = tiles::take_focus(&self.sidebar);
        while let Some(child) = self.sidebar.first_child() {
            self.sidebar.remove(&child);
        }
        let s = self.structure();
        let prefs = self.prefs();
        let untagged = s.tagged.iter().filter(|n| n.parent() == TAGS_DIR).count();
        let mut sources = Vec::new();
        let mut add = |row: gtk::ListBoxRow, source: Option<Source>| {
            self.sidebar.append(&row);
            sources.push(source);
        };
        // Notes can be dropped on the rows of folders.
        let takes = |row: &gtk::ListBoxRow, folder: &str| {
            let (w, folder) = (self.clone(), folder.to_string());
            home::droppable(row, "note", move |path| w.move_later(path, folder.clone()));
        };
        add(sidebar_row("go-home-symbolic", "Home", None), Some(Source::Home));
        let row = sidebar_row("document-edit-symbolic", "Quick Notes", Some(s.quick.len()));
        takes(&row, "");
        add(row, Some(Source::Quick));
        add(heading_row("Tags"), None);
        add(sidebar_row("view-list-symbolic", "All Tagged", Some(s.tagged.len())), Some(Source::AllTagged));
        let row = sidebar_row("text-x-generic-symbolic", "Untagged", Some(untagged));
        takes(&row, TAGS_DIR);
        add(row, Some(Source::Untagged));
        for tag in &s.tags {
            let count = s.tagged.iter().filter(|n| paths::tag_of(&n.path) == Some(tag)).count();
            let row = sidebar_row("", &format!("# {tag}"), Some(count));
            takes(&row, &format!("{TAGS_DIR}/{tag}"));
            let (w, t) = (self.clone(), tag.clone());
            home::on_menu(&row, move |at, x, y| w.show_tag_menu(&t, &at, x, y));
            add(row, Some(Source::Tag(tag.clone())));
        }
        add(heading_row("Pages"), None);
        for page in &s.pages {
            let (row, source) = match page {
                Page::Single(n) => {
                    let row = sidebar_row("x-office-document-symbolic", &page.name(), None);
                    (row, Source::Page(n.path.clone()))
                }
                Page::Folder { path, notes } => {
                    let row = sidebar_row("folder-symbolic", &page.name(), Some(notes.len()));
                    takes(&row, path);
                    (row, Source::Folder(path.clone()))
                }
            };
            let path = page.path().to_string();
            if let Some(icon) = row.child().and_then(|b| b.first_child()) {
                set_accent(&icon, prefs.accent(&path));
            }
            home::draggable(&row, "page", &path);
            let (w, before) = (self.clone(), path.clone());
            home::droppable(&row, "page", move |dragged| {
                w.home_event(Event::PlacePage(dragged, Some(before.clone())));
            });
            let w = self.clone();
            home::on_menu(&row, move |at, x, y| w.show_page_menu(&path, &at, x, y));
            add(row, Some(source));
        }
        if !s.archived.is_empty() {
            add(heading_row(""), None);
            let row = sidebar_row("user-trash-symbolic", "Archive", Some(s.archived.len()));
            takes(&row, ARCHIVE_DIR);
            add(row, Some(Source::Archive));
        }
        let current = self.source.borrow().clone();
        if let Some(i) = sources.iter().position(|s| s.as_ref() == Some(&current)) {
            self.sidebar.select_row(self.sidebar.row_at_index(i as i32).as_ref());
        }
        *self.sidebar_sources.borrow_mut() = sources;
        tiles::give_focus(&self.sidebar, focused);
        self.rebuilding.set(false);
    }

    fn select_source(self: &Rc<Self>, source: Source) {
        let changed = *self.source.borrow() != source;
        *self.folder.borrow_mut() = match &source {
            Source::Folder(p) => Some(p.clone()),
            _ => None,
        };
        *self.source.borrow_mut() = source.clone();
        if changed {
            self.search_bar.set_search_mode(false);
        }
        if source == Source::Home {
            self.close_note();
            self.content.set_visible_child_name("home");
            // Closing may have renamed the note.
            self.refresh();
            return;
        }
        self.content.set_visible_child_name("notes");
        self.rebuild_list();
        if let Source::Page(path) = source {
            self.open_note(&path, false);
        }
    }

    // ---- Note list ---------------------------------------------------------------------------

    fn rebuild_list(self: &Rc<Self>) {
        self.rebuilding.set(true);
        let focused = tiles::take_focus(&self.list);
        tiles::take_focus(&self.crumbs);
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        while let Some(child) = self.crumbs.first_child() {
            self.crumbs.remove(&child);
        }
        self.crumbs.set_visible(false);
        let source = self.source.borrow().clone();
        let query = self.search.text().trim().to_string();
        let lib = self.library.borrow();
        let s = lib.structure();
        let mut actions = Vec::new();
        let title: String;
        let mut subtitle = String::new();

        let notes: Option<Vec<Note>> = match &source {
            Source::Home => {
                title = "Home".into();
                Some(Vec::new())
            }
            Source::Archive => {
                title = "Archive".into();
                Some(s.archived.clone())
            }
            Source::Quick => {
                title = "Quick Notes".into();
                Some(s.quick.clone())
            }
            Source::AllTagged => {
                title = "All Tagged".into();
                Some(s.tagged.clone())
            }
            Source::Untagged => {
                title = "Untagged".into();
                Some(s.tagged.iter().filter(|n| n.parent() == TAGS_DIR).cloned().collect())
            }
            Source::Tag(tag) => {
                title = format!("# {tag}");
                Some(s.tagged.iter().filter(|n| paths::tag_of(&n.path) == Some(tag.as_str())).cloned().collect())
            }
            Source::Page(path) => {
                title = lib.note(path).map(|n| n.title.clone()).unwrap_or_else(|| note_text::title(path).into());
                Some(lib.note(path).cloned().into_iter().collect())
            }
            Source::Folder(top) => {
                let folder = self.folder.borrow().clone().unwrap_or_else(|| top.clone());
                title = paths::name(top).to_string();
                if folder != *top {
                    subtitle = folder.strip_prefix(&format!("{top}/")).unwrap_or(&folder).to_string();
                    self.show_crumbs(top, &folder);
                }
                let items = if query.is_empty() {
                    folder_tree::build(&folder, &lib.notes, &lib.folders, &self.expanded.borrow())
                } else {
                    folder_tree::search(&folder, &lib.notes, &query)
                };
                for item in items {
                    let (row, action) = self.tree_row(&item);
                    match &action {
                        RowAction::Open(path) => self.add_note_menu(&row, path),
                        RowAction::Enter(path) => {
                            let (w, p) = (self.clone(), path.clone());
                            home::on_menu(&row, move |at, x, y| w.show_folder_menu(&p, &at, x, y));
                            let (w, p) = (self.clone(), path.clone());
                            home::droppable(&row, "note", move |note| w.move_later(note, p.clone()));
                        }
                        RowAction::None => {}
                    }
                    self.list.append(&row);
                    actions.push(action);
                }
                None
            }
        };
        if let Some(notes) = notes {
            for note in notes.iter().filter(|n| query.is_empty() || folder_tree::matches(n, n.file_name(), &query)) {
                let row = note_row(note, None, 0);
                self.add_note_menu(&row, &note.path);
                self.list.append(&row);
                actions.push(RowAction::Open(note.path.clone()));
            }
        }
        if actions.is_empty() {
            let empty = gtk::Label::new(Some(if query.is_empty() { "No notes yet" } else { "Nothing found" }));
            empty.add_css_class("dim-label");
            empty.set_margin_top(24);
            let row = gtk::ListBoxRow::builder().child(&empty).activatable(false).selectable(false).build();
            self.list.append(&row);
            actions.push(RowAction::None);
        }
        drop(lib);
        let page = match &source {
            Source::Page(p) | Source::Folder(p) => self.prefs.borrow().accent(p),
            _ => Default::default(),
        };
        set_accent(&self.list_title, page);
        self.list_title.set_title(&title);
        self.list_title.set_subtitle(&subtitle);
        self.list_page.set_title(&title);
        *self.list_actions.borrow_mut() = actions;
        self.select_open_in_list();
        tiles::give_focus(&self.list, focused);
        self.rebuilding.set(false);
    }

    fn add_note_menu(self: &Rc<Self>, row: &gtk::ListBoxRow, path: &str) {
        let (w, p) = (self.clone(), path.to_string());
        home::on_menu(row, move |at, x, y| {
            w.show_menu(&w.note_menu(&p), &at, x, y);
        });
        home::draggable(row, "note", path);
    }

    /// The breadcrumb above a folder inside a page folder: one button per folder from the page down.
    fn show_crumbs(self: &Rc<Self>, top: &str, folder: &str) {
        self.crumbs.set_visible(true);
        let relative = folder.strip_prefix(&format!("{PAGES_DIR}/")).unwrap_or(folder);
        let top_depth = top.matches('/').count();
        for (i, (name, path)) in folder_tree::crumbs(relative).into_iter().enumerate() {
            let full = format!("{PAGES_DIR}/{path}");
            if full.matches('/').count() < top_depth {
                continue;
            }
            if i > 0 {
                let sep = gtk::Label::new(Some("/"));
                sep.add_css_class("dim-label");
                self.crumbs.append(&sep);
            }
            let b = gtk::Button::with_label(&name);
            b.add_css_class("flat");
            if full == folder {
                b.set_sensitive(false);
            }
            let w = self.clone();
            b.connect_clicked(move |_| {
                *w.folder.borrow_mut() = Some(full.clone());
                w.rebuild_list();
            });
            self.crumbs.append(&b);
        }
    }

    fn tree_row(self: &Rc<Self>, item: &TreeItem) -> (gtk::ListBoxRow, RowAction) {
        match item {
            TreeItem::Note { note, file_name, depth } => {
                (note_row(note, Some(file_name), *depth), RowAction::Open(note.path.clone()))
            }
            TreeItem::Folder { path, depth, expanded, note_count, folder_count } => {
                let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                b.set_margin_start(16 * *depth as i32);
                let expander =
                    gtk::Button::from_icon_name(if *expanded { "pan-down-symbolic" } else { "pan-end-symbolic" });
                expander.add_css_class("flat");
                expander.add_css_class("circular");
                expander.set_valign(gtk::Align::Center);
                expander.set_tooltip_text(Some(if *expanded { "Collapse" } else { "Expand" }));
                let w = self.clone();
                let p = path.clone();
                expander.connect_clicked(move |_| {
                    {
                        let mut ex = w.expanded.borrow_mut();
                        if !ex.remove(&p) {
                            ex.insert(p.clone());
                        }
                    }
                    w.rebuild_list();
                });
                b.append(&expander);
                b.append(&gtk::Image::from_icon_name("folder-symbolic"));
                let name = gtk::Label::new(Some(paths::name(path)));
                name.set_xalign(0.0);
                name.set_hexpand(true);
                name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                name.add_css_class("heading");
                b.append(&name);
                let count = gtk::Label::new(Some(&count_text(*note_count, *folder_count)));
                count.add_css_class("dim-label");
                count.add_css_class("caption");
                b.append(&count);
                let row = gtk::ListBoxRow::builder().child(&b).build();
                row.set_tooltip_text(Some("Open folder"));
                (row, RowAction::Enter(path.clone()))
            }
            TreeItem::Empty { depth, .. } => {
                let l = gtk::Label::new(Some("Empty"));
                l.add_css_class("dim-label");
                l.set_xalign(0.0);
                l.set_margin_start(16 * *depth as i32 + 48);
                (gtk::ListBoxRow::builder().child(&l).activatable(false).selectable(false).build(), RowAction::None)
            }
        }
    }

    fn select_open_in_list(&self) {
        let path = self.open.borrow().as_ref().map(|o| o.path.clone());
        let index = path
            .and_then(|p| self.list_actions.borrow().iter().position(|a| matches!(a, RowAction::Open(x) if *x == p)));
        match index {
            Some(i) => self.list.select_row(self.list.row_at_index(i as i32).as_ref()),
            None => self.list.unselect_all(),
        }
    }

    // ---- The open note -----------------------------------------------------------------------

    fn open_file(&self) -> Option<PathBuf> {
        let store = self.store.borrow();
        let open = self.open.borrow();
        Some(store.as_ref()?.file(&open.as_ref()?.path))
    }

    pub(crate) fn open_note(self: &Rc<Self>, path: &str, fresh: bool) {
        if self.open.borrow().as_ref().is_some_and(|o| o.path == path) {
            self.inner.set_show_content(true);
            return;
        }
        self.close_note();
        let Some(store) = self.store.borrow().clone() else { return };
        let text = match store.read(path) {
            Ok(t) => t,
            Err(e) => {
                self.toast(&format!("Can't open the note: {e}"));
                return;
            }
        };
        *self.open.borrow_mut() = Some(OpenNote { path: path.to_string(), disk: text.clone(), fresh });
        self.editor.load(store, path, &text);
        self.rebuild_toc();
        self.show_note_widgets(true);
        self.update_note_title(path, &text);
        let source = self.prefer_source.get();
        self.switching.set(true);
        self.source_toggle.set_active(source);
        self.switching.set(false);
        if source {
            self.set_buffer_text(&text);
            self.note_stack.set_visible_child_name("source");
            self.source_view.grab_focus();
        } else {
            self.note_stack.set_visible_child_name("rendered");
        }
        // A new note opens with its title selected, so typing names it.
        if fresh && !source {
            self.editor.select_title();
        }
        self.select_open_in_list();
        self.inner.set_show_content(true);
    }

    /// Saves what is pending and gives the note the name its title asks for. A new note closed
    /// without any change is dropped again. Returns where the note is now, if there is one.
    pub(crate) fn close_note(self: &Rc<Self>) -> Option<String> {
        if self.open.borrow().is_some() && !self.source_toggle.is_active() {
            self.editor.finish();
        }
        self.save_now();
        let open = self.open.borrow_mut().take()?;
        let store = self.store()?;
        let text = store.read(&open.path).unwrap_or_default();
        let result: io::Result<Option<String>> = if open.fresh && text == note_text::NEW_NOTE_TEXT {
            store.discard_new(&open.path).map(|_| None)
        } else {
            store.rename_to_title(&open.path, open.fresh).map(|new| new.or(Some(open.path.clone())))
        };
        let path = match result {
            Ok(path) => path,
            Err(e) => {
                self.toast(&format!("Couldn't tidy up the note's name: {e}"));
                Some(open.path.clone())
            }
        };
        if let Some(new) = path.as_ref().filter(|p| **p != open.path && open.path.starts_with(PAGES_DIR)) {
            // A page keeps its colour and place under its new name, and stays selected.
            if paths::parent(&open.path) == PAGES_DIR {
                let _ = PagePrefs::update(&store, |p| p.renamed(&open.path, Some(new)));
            }
            if self.source() == Source::Page(open.path.clone()) {
                *self.source.borrow_mut() = Source::Page(new.clone());
            }
        }
        self.show_note_widgets(false);
        self.loading.set(true);
        self.source_buffer.set_text("");
        self.loading.set(false);
        self.editor.clear();
        self.list.unselect_all();
        path
    }

    fn show_note_widgets(&self, visible: bool) {
        self.source_toggle.set_visible(visible);
        for w in &self.note_actions {
            w.set_visible(visible);
        }
        if !visible {
            self.note_stack.set_visible_child_name("none");
            self.note_title.set_title("");
            self.note_title.set_subtitle("");
            self.note_page.set_title("Note");
        }
    }

    fn update_note_title(&self, path: &str, text: &str) {
        let (title, _) = note_text::index(path, text);
        self.note_title.set_title(&title);
        self.note_title.set_subtitle(path);
        self.note_page.set_title(&title);
    }

    /// After every change in the live editor: save it, and keep the contents up to date.
    fn editor_changed(self: &Rc<Self>) {
        self.schedule_save();
        self.rebuild_toc();
    }

    fn rebuild_toc(&self) {
        let parsed = if self.source_toggle.is_active() { md::parse(&self.buffer_text()) } else { self.editor.blocks() };
        while let Some(child) = self.toc_list.first_child() {
            self.toc_list.remove(&child);
        }
        let entries = toc::of(&parsed);
        if entries.is_empty() {
            let l = gtk::Label::new(Some("No headings"));
            l.add_css_class("dim-label");
            l.set_margin_top(12);
            l.set_margin_bottom(12);
            self.toc_list.append(&gtk::ListBoxRow::builder().child(&l).activatable(false).selectable(false).build());
        }
        for e in entries {
            let l = gtk::Label::new(Some(&e.text));
            l.set_xalign(0.0);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            l.set_max_width_chars(40);
            l.set_margin_start(12 * (e.level as i32 - 1));
            if e.level == 1 {
                l.add_css_class("heading");
            }
            let row = gtk::ListBoxRow::builder().child(&l).build();
            row.set_widget_name(&format!("block-{}", e.index));
            self.toc_list.append(&row);
        }
    }

    fn scroll_to_block(&self, index: usize) {
        if self.source_toggle.is_active() {
            let text = self.buffer_text();
            let line: usize = md::parse(&text).iter().take(index).map(|b| b.line_count()).sum();
            if let Some(mut iter) = self.source_buffer.iter_at_line(line as i32) {
                self.source_buffer.place_cursor(&iter);
                self.source_view.scroll_to_iter(&mut iter, 0.0, true, 0.0, 0.1);
                self.source_view.grab_focus();
            }
            return;
        }
        self.editor.scroll_to_block(index);
    }

    fn follow_link(self: &Rc<Self>, uri: &str) {
        let Some(store) = self.store.borrow().clone() else { return };
        let Some(path) = self.open.borrow().as_ref().map(|o| o.path.clone()) else { return };
        if let Some(name) = uri.strip_prefix("wiki:") {
            let name = name.split('#').next().unwrap_or(name).trim().to_lowercase();
            let target = {
                let lib = self.library.borrow();
                lib.notes
                    .iter()
                    .find(|n| n.file_name().to_lowercase() == name || n.title.to_lowercase() == name)
                    .map(|n| n.path.clone())
            };
            match target {
                Some(t) => self.open_note(&t, false),
                None => self.toast("No note with that name"),
            }
            return;
        }
        if uri.starts_with('#') {
            return;
        }
        if uri.contains("://") || uri.starts_with("mailto:") {
            gtk::UriLauncher::new(uri).launch(Some(&self.window), gio::Cancellable::NONE, |_| {});
            return;
        }
        let Some(file) = store.resolve_link(&path, uri) else { return };
        if !file.exists() {
            self.toast("The linked file doesn't exist");
            return;
        }
        let relative = file.strip_prefix(&store.root).ok().map(|r| r.to_string_lossy().replace('\\', "/"));
        match relative {
            Some(rel) if paths::is_note(&rel) => self.open_note(&rel, false),
            _ => gtk::FileLauncher::new(Some(&gio::File::for_path(&file))).launch(
                Some(&self.window),
                gio::Cancellable::NONE,
                |_| {},
            ),
        }
    }

    /// After a change on disk: shows the open note's new text, unless it is being edited (then the
    /// next save notices and keeps both versions).
    fn reload_open_note(self: &Rc<Self>) {
        let Some(store) = self.store.borrow().clone() else { return };
        let Some((path, known)) = self.open.borrow().as_ref().map(|o| (o.path.clone(), o.disk.clone())) else { return };
        if self.save_pending.borrow().is_some() {
            return;
        }
        match store.read(&path) {
            Ok(text) if text != known => {
                if let Some(o) = self.open.borrow_mut().as_mut() {
                    o.disk = text.clone();
                }
                self.update_note_title(&path, &text);
                if self.source_toggle.is_active() {
                    self.replace_buffer_keeping_cursor(&text);
                } else {
                    self.editor.reload(&text);
                }
                self.rebuild_toc();
            }
            Ok(_) => {}
            Err(_) if !store.exists(&path) => {
                // Moved or deleted elsewhere. Nothing unsaved is lost: pending changes were saved above.
                self.open.borrow_mut().take();
                self.show_note_widgets(false);
                self.toast("The note was moved or deleted");
            }
            Err(_) => {}
        }
    }

    // ---- Editing the Markdown ----------------------------------------------------------------

    fn set_source_mode(self: &Rc<Self>, on: bool) {
        if self.open.borrow().is_none() {
            return;
        }
        if on {
            self.editor.finish();
            let text = self.editor.text();
            self.set_buffer_text(&text);
            self.note_stack.set_visible_child_name("source");
            self.source_view.grab_focus();
        } else {
            let text = self.buffer_text();
            self.editor.set_text(&text);
            self.note_stack.set_visible_child_name("rendered");
        }
        self.rebuild_toc();
    }

    /// The open note's text as it is being edited, in whichever editor is showing.
    fn current_text(&self) -> String {
        if self.source_toggle.is_active() { self.buffer_text() } else { self.editor.text() }
    }

    fn buffer_text(&self) -> String {
        let (start, end) = self.source_buffer.bounds();
        self.source_buffer.text(&start, &end, true).to_string()
    }

    fn set_buffer_text(&self, text: &str) {
        self.loading.set(true);
        self.source_buffer.begin_irreversible_action();
        self.source_buffer.set_text(text);
        self.source_buffer.end_irreversible_action();
        self.loading.set(false);
        let start = self.source_buffer.start_iter();
        self.source_buffer.place_cursor(&start);
        // A fresh note starts with its title selected, so typing names it.
        let fresh = self.open.borrow().as_ref().is_some_and(|o| o.fresh);
        if fresh && text == note_text::NEW_NOTE_TEXT {
            let a = self.source_buffer.iter_at_offset(2);
            let b = self.source_buffer.iter_at_offset(2 + note_text::NEW_NOTE_TITLE.chars().count() as i32);
            self.source_buffer.select_range(&a, &b);
        }
    }

    fn replace_buffer_keeping_cursor(&self, text: &str) {
        let offset = self.source_buffer.cursor_position();
        self.set_buffer_text(text);
        let iter = self.source_buffer.iter_at_offset(offset);
        self.source_buffer.place_cursor(&iter);
    }

    fn schedule_save(self: &Rc<Self>) {
        if let Some(id) = self.save_pending.borrow_mut().take() {
            id.remove();
        }
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(700), move || {
            if let Some(w) = w.upgrade() {
                w.save_pending.borrow_mut().take();
                w.save_text();
            }
        });
        *self.save_pending.borrow_mut() = Some(id);
    }

    /// Saves now if a save is pending.
    fn save_now(self: &Rc<Self>) {
        let pending = self.save_pending.borrow_mut().take();
        if let Some(id) = pending {
            id.remove();
            self.save_text();
        }
    }

    /// Writes the editor's text. If the note changed on disk since it was loaded (the Nextcloud
    /// client brought a newer version), nothing is overwritten: the editor's text is saved as a
    /// conflict copy next to it and the newer version is loaded.
    fn save_text(self: &Rc<Self>) {
        let Some(store) = self.store.borrow().clone() else { return };
        let Some((path, known)) = self.open.borrow().as_ref().map(|o| (o.path.clone(), o.disk.clone())) else { return };
        let text = self.current_text();
        if text == known {
            return;
        }
        let on_disk = store.read(&path).ok();
        if on_disk.as_ref().is_some_and(|d| *d != known) {
            let theirs = on_disk.unwrap();
            let copy = conflict_path(&store, &path);
            match store.save(&copy, &text) {
                Ok(()) => self.toast(&format!(
                    "The note changed elsewhere. Your version is kept as “{}”",
                    note_text::title(&copy)
                )),
                Err(e) => {
                    self.toast(&format!("Couldn't save: {e}"));
                    return;
                }
            }
            if let Some(o) = self.open.borrow_mut().as_mut() {
                o.disk = theirs.clone();
            }
            if self.source_toggle.is_active() {
                self.replace_buffer_keeping_cursor(&theirs);
            } else {
                self.editor.reload(&theirs);
            }
            self.rebuild_toc();
            self.update_note_title(&path, &theirs);
            return;
        }
        match store.save(&path, &text) {
            Ok(()) => {
                if let Some(o) = self.open.borrow_mut().as_mut() {
                    o.disk = text.clone();
                }
                self.update_note_title(&path, &text);
            }
            Err(e) => self.toast(&format!("Couldn't save: {e}")),
        }
    }

    // ---- Creating and deleting ---------------------------------------------------------------

    /// The folder a new note goes into: the one on screen.
    fn new_note_folder(&self) -> String {
        match &*self.source.borrow() {
            Source::Home | Source::Quick | Source::Archive => String::new(),
            Source::AllTagged | Source::Untagged => TAGS_DIR.into(),
            Source::Tag(t) => format!("{TAGS_DIR}/{t}"),
            Source::Page(_) => PAGES_DIR.into(),
            Source::Folder(top) => self.folder.borrow().clone().unwrap_or_else(|| top.clone()),
        }
    }

    fn new_note(self: &Rc<Self>) {
        let Some(store) = self.store.borrow().clone() else { return };
        self.close_note();
        let folder = self.new_note_folder();
        let now = chrono::Local::now().naive_local();
        match store.create(&folder, None, note_text::NEW_NOTE_TEXT, now) {
            Ok(path) => {
                self.refresh();
                let source = self.source();
                if matches!(source, Source::Home | Source::Archive) {
                    self.set_source(Source::Quick);
                }
                self.open_note(&path, true);
                // Only now: selecting a page opens its note, and not as a new one.
                if let Source::Page(_) = source {
                    self.set_source(Source::Page(path));
                }
            }
            Err(e) => self.toast(&format!("Couldn't create the note: {e}")),
        }
    }

    // ---- Updates ------------------------------------------------------------------------------

    /// Looks for a newer build shortly after the start and then every few hours, and installs it.
    fn start_update_checks(self: &Rc<Self>) {
        if update::prefix().is_none() {
            return; // not installed under ~/.local: a developer's build, never replaced
        }
        let w = Rc::downgrade(self);
        glib::timeout_add_seconds_local_once(5, move || {
            if let Some(w) = w.upgrade() {
                w.check_for_update(false);
            }
        });
        let w = Rc::downgrade(self);
        glib::timeout_add_seconds_local(3 * 60 * 60, move || match w.upgrade() {
            Some(w) => {
                w.check_for_update(false);
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    /// Checks for a newer build and installs it in the background; the banner then offers to
    /// restart. `manual`: asked for from the menu, so say what happened even when nothing did.
    fn check_for_update(self: &Rc<Self>, manual: bool) {
        let Some(prefix) = update::prefix() else {
            if manual {
                self.toast("This copy isn't installed in ~/.local, so it doesn't update itself");
            }
            return;
        };
        if self.updating.replace(true) {
            return;
        }
        let current = self.installed_build.get();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let result = update::check(current).and_then(|found| match found {
                Some(u) => update::download_and_install(&u, &prefix).map(|bin| Some((u, bin))),
                None => Ok(None),
            });
            let _ = tx.send_blocking(result);
        });
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(w) = w.upgrade() else { return };
            w.updating.set(false);
            match result {
                Ok(Some((u, bin))) => {
                    w.installed_build.set(u.build);
                    *w.restart_into.borrow_mut() = Some(bin);
                    w.banner.set_title(&format!("Pigeon Notes {} is installed", u.version));
                    w.banner.set_button_label(Some("Restart"));
                    w.banner.set_revealed(true);
                }
                Ok(None) if manual => {
                    w.toast(&format!("Pigeon Notes {} is the newest version", update::version_of(current)))
                }
                Ok(None) => {}
                // Offline or GitHub unreachable: only worth mentioning when asked.
                Err(e) if manual => w.toast(&format!("Couldn't update: {e}")),
                Err(e) => eprintln!("update: {e}"),
            }
        });
    }

    /// Closes the window (saving the open note) and starts the newly installed build.
    fn restart(self: &Rc<Self>) {
        if let Some(bin) = self.restart_into.borrow().clone() {
            update::restart_into(bin);
        }
        self.window.close();
    }

    pub(crate) fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(text));
    }
}

/// Moves a file or folder to the desktop's trash.
fn trash(path: &Path) -> io::Result<()> {
    gio::File::for_path(path).trash(gio::Cancellable::NONE).map_err(|e| io::Error::other(e.to_string()))
}

/// A free name for a conflict copy of `path`: `Name (conflict 2026-10-08 13-30).md`, as the Android app names them.
fn conflict_path(store: &Store, path: &str) -> String {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M");
    let stem = note_text::title(path);
    let dir = paths::parent(path);
    let mut candidate = paths::join(dir, &format!("{stem} (conflict {stamp}).md"));
    let mut n = 2;
    while store.exists(&candidate) {
        candidate = paths::join(dir, &format!("{stem} (conflict {stamp}) {n}.md"));
        n += 1;
    }
    candidate
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().child(child).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build()
}

fn sidebar_row(icon: &str, label: &str, count: Option<usize>) -> gtk::ListBoxRow {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    if !icon.is_empty() {
        b.append(&gtk::Image::from_icon_name(icon));
    }
    let l = gtk::Label::new(Some(label));
    l.set_xalign(0.0);
    l.set_hexpand(true);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    if icon.is_empty() {
        l.set_margin_start(26);
    }
    b.append(&l);
    if let Some(c) = count {
        let c = gtk::Label::new(Some(&c.to_string()));
        c.add_css_class("dim-label");
        c.add_css_class("caption");
        b.append(&c);
    }
    gtk::ListBoxRow::builder().child(&b).build()
}

fn heading_row(text: &str) -> gtk::ListBoxRow {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.add_css_class("sidebar-heading");
    l.add_css_class("dim-label");
    l.add_css_class("caption-heading");
    gtk::ListBoxRow::builder().child(&l).activatable(false).selectable(false).build()
}

/// A note in the list: its title, first line and when it changed. `file_name` is shown in page
/// folders, where names are curated by hand.
fn note_row(note: &Note, file_name: Option<&str>, depth: usize) -> gtk::ListBoxRow {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    b.set_margin_top(6);
    b.set_margin_bottom(6);
    // Notes in a folder tree line up with the folder names next to the expander buttons.
    b.set_margin_start(16 * depth as i32 + if file_name.is_some() { 36 } else { 0 });
    let title = gtk::Label::new(Some(if note.title.is_empty() { note.file_name() } else { &note.title }));
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.add_css_class("heading");
    b.append(&title);
    if !note.preview.is_empty() {
        let p = gtk::Label::new(Some(&note.preview));
        p.set_xalign(0.0);
        p.set_wrap(true);
        p.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        p.set_lines(2);
        p.set_ellipsize(gtk::pango::EllipsizeMode::End);
        p.add_css_class("dim-label");
        b.append(&p);
    }
    let mut meta = format_time(note.modified);
    // A conflict copy looks like the note it was copied from but for its name.
    let file_name = file_name.or_else(|| note.file_name().contains("(conflict ").then(|| note.file_name()));
    if let Some(name) = file_name.filter(|n| *n != note.title) {
        meta = format!("{name} · {meta}");
    }
    let m = gtk::Label::new(Some(&meta));
    m.set_xalign(0.0);
    m.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    m.add_css_class("dim-label");
    m.add_css_class("caption");
    b.append(&m);
    gtk::ListBoxRow::builder().child(&b).build()
}

fn count_text(notes: usize, folders: usize) -> String {
    match (notes, folders) {
        (n, 0) => n.to_string(),
        (n, f) => format!("{n} · {f} 📁"),
    }
}

/// Today's changes by time, older ones by date.
pub(crate) fn format_time(millis: i64) -> String {
    let Ok(t) = glib::DateTime::from_unix_local(millis / 1000) else { return String::new() };
    let Ok(now) = glib::DateTime::now_local() else { return String::new() };
    let fmt = if t.ymd() == now.ymd() {
        "%H:%M"
    } else if t.year() == now.year() {
        "%e %b, %H:%M"
    } else {
        "%e %b %Y"
    };
    t.format(fmt).map(|s| s.trim().to_string()).unwrap_or_default()
}
