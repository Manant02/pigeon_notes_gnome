//! The main window: the tiers in the sidebar, the notes of the selected tier in the middle and the
//! open note on the right. The folder on disk is the truth: every change in it (from this app, the
//! Nextcloud client or another editor) is picked up by a file watcher and shown.

use crate::blocks::{self, Context};
use crate::settings::Settings;
use crate::update;
use adw::prelude::*;
use gtk::{gio, glib};
use pigeon_core::folder_tree::{self, TreeItem};
use pigeon_core::library::{Library, Note, Page};
use pigeon_core::markdown::{blocks as md, render, toc};
use pigeon_core::note_text;
use pigeon_core::paths::{self, PAGES_DIR, TAGS_DIR};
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

/// What the middle column shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Quick,
    AllTagged,
    Untagged,
    Tag(String),
    /// A single page (`Pages/Name.md`): the list holds just it.
    Page(String),
    /// A page folder (`Pages/Name`); the folder on screen may be one inside it.
    Folder(String),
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
    rendered: gtk::Box,
    rendered_scroll: gtk::ScrolledWindow,
    block_widgets: RefCell<Vec<gtk::Widget>>,
    source_view: sourceview5::View,
    source_buffer: sourceview5::Buffer,
    source_toggle: gtk::ToggleButton,
    toc_list: gtk::ListBox,
    toc_popover: gtk::Popover,
    note_actions: Vec<gtk::Widget>,

    store: RefCell<Option<Store>>,
    library: RefCell<Library>,
    source: RefCell<Source>,
    folder: RefCell<Option<String>>,
    expanded: RefCell<HashSet<String>>,
    watcher: RefCell<Option<notify::RecommendedWatcher>>,
    open: RefCell<Option<OpenNote>>,
    /// Set while the editor's text is replaced by the app, so that isn't taken for typing.
    loading: Cell<bool>,
    /// The pictures shown in the Markdown editor, with their full size, and the editor width they
    /// were last fitted to.
    editor_pictures: RefCell<Vec<(gtk::Picture, i32, i32)>>,
    editor_width: Cell<i32>,
    save_pending: RefCell<Option<glib::SourceId>>,
    /// Set while lists are rebuilt, so the selection changes that causes are ignored.
    rebuilding: Cell<bool>,
    /// Whether notes open in the Markdown editor: the reader's last choice. New notes always do.
    prefer_source: Cell<bool>,
    /// Set while the app itself flips the editor toggle.
    switching: Cell<bool>,
    /// Says when a newer build has been installed and offers to restart into it.
    banner: adw::Banner,
    /// The newest build installed so far: this one, or one installed by an update while running.
    installed_build: Cell<u32>,
    /// Set while an update is checked for or installed, so two never run at once.
    updating: Cell<bool>,
    /// The binary of an update installed while running.
    restart_into: RefCell<Option<PathBuf>>,
}

impl Window {
    pub fn new(app: &adw::Application) -> Rc<Window> {
        // Sidebar: the tiers.
        let sidebar = gtk::ListBox::new();
        sidebar.add_css_class("navigation-sidebar");
        let sidebar_header = adw::HeaderBar::new();
        let menu = gio::Menu::new();
        menu.append(Some("New Note"), Some("win.new-note"));
        menu.append(Some("Choose Notes Folder…"), Some("win.choose-folder"));
        menu.append(Some("Check for Updates"), Some("win.check-updates"));
        menu.append(Some("About Pigeon Notes"), Some("app.about"));
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .tooltip_text("Main Menu")
            .build();
        sidebar_header.pack_end(&menu_button);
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
        let toc_scroll = gtk::ScrolledWindow::builder()
            .child(&toc_list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(500)
            .min_content_width(260)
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
        let note_menu = gio::Menu::new();
        note_menu.append(Some("Open in Text Editor"), Some("win.open-external"));
        note_menu.append(Some("Show in Files"), Some("win.show-in-files"));
        note_menu.append(Some("Move to Trash"), Some("win.delete-note"));
        let note_menu_button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&note_menu)
            .tooltip_text("Note Menu")
            .build();
        note_header.pack_end(&note_menu_button);
        note_header.pack_end(&toc_button);
        note_header.pack_end(&source_toggle);

        let rendered = gtk::Box::new(gtk::Orientation::Vertical, 12);
        rendered.add_css_class("note");
        rendered.set_valign(gtk::Align::Start);
        let clamp = adw::Clamp::builder().maximum_size(760).tightening_threshold(600).child(&rendered).build();
        let rendered_scroll = gtk::ScrolledWindow::builder()
            .child(&clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();

        let source_buffer = sourceview5::Buffer::new(None);
        if let Some(md) = sourceview5::LanguageManager::default().language("markdown") {
            source_buffer.set_language(Some(&md));
        }
        blocks::apply_scheme(&source_buffer);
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
        note_stack.add_named(&rendered_scroll, Some("rendered"));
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
        let inner_page = adw::NavigationPage::new(&inner, "Notes");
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
        let welcome = adw::StatusPage::builder()
            .icon_name("folder-documents-symbolic")
            .title("Where Are Your Notes?")
            .description("Choose the Notes folder that the Nextcloud desktop client keeps in sync, for example ~/Nextcloud/Notes.")
            .child(&choose)
            .build();
        let welcome_view = adw::ToolbarView::new();
        welcome_view.add_top_bar(&adw::HeaderBar::new());
        welcome_view.set_content(Some(&welcome));

        let main_stack = gtk::Stack::new();
        main_stack.add_named(&welcome_view, Some("welcome"));
        main_stack.add_named(&outer, Some("notes"));
        let banner = adw::Banner::new("");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&banner);
        content.append(&main_stack);
        main_stack.set_vexpand(true);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&content));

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
            rendered,
            rendered_scroll,
            block_widgets: RefCell::default(),
            source_view,
            source_buffer,
            source_toggle,
            toc_list,
            toc_popover,
            note_actions: vec![toc_button.upcast(), note_menu_button.upcast()],
            store: RefCell::default(),
            library: RefCell::default(),
            source: RefCell::new(Source::Quick),
            folder: RefCell::default(),
            expanded: RefCell::default(),
            watcher: RefCell::default(),
            open: RefCell::default(),
            loading: Cell::new(false),
            editor_pictures: RefCell::default(),
            editor_width: Cell::new(0),
            save_pending: RefCell::default(),
            rebuilding: Cell::new(false),
            prefer_source: Cell::new(false),
            switching: Cell::new(false),
            banner,
            installed_build: Cell::new(update::build()),
            updating: Cell::new(false),
            restart_into: RefCell::default(),
        });
        win.connect_signals();
        win.add_actions();
        win.show_note_widgets(false);

        let settings = Settings::load();
        if let Some(dir) = settings.notes_dir.filter(|d| d.is_dir()).or_else(Settings::guess_notes_dir) {
            win.set_notes_dir(dir);
        }
        win.start_update_checks();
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
            if !w.switching.get() {
                w.prefer_source.set(t.is_active());
            }
            w.set_source_mode(t.is_active());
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

        // The pictures in the editor follow its width; a text view has no signal for that.
        let w = Rc::downgrade(self);
        self.source_view.add_tick_callback(move |view, _| {
            let Some(w) = w.upgrade() else { return glib::ControlFlow::Break };
            if view.width() != w.editor_width.get() {
                w.fit_editor_pictures();
            }
            glib::ControlFlow::Continue
        });

        let buffers = self.source_buffer.clone();
        adw::StyleManager::default().connect_dark_notify(move |_| blocks::apply_scheme(&buffers));

        let w = self.clone();
        self.window.connect_close_request(move |_| {
            w.close_note();
            glib::Propagation::Proceed
        });
    }

    fn add_actions(self: &Rc<Self>) {
        let action = |name: &str, f: WinAction| {
            let a = gio::SimpleAction::new(name, None);
            let w = self.clone();
            a.connect_activate(move |_, _| f(&w));
            self.window.add_action(&a);
        };
        action("choose-folder", Box::new(|w| w.choose_folder()));
        action("new-note", Box::new(|w| w.new_note()));
        action("delete-note", Box::new(|w| w.delete_note()));
        action(
            "toggle-source",
            Box::new(|w| {
                if w.open.borrow().is_some() {
                    w.source_toggle.set_active(!w.source_toggle.is_active());
                }
            }),
        );
        action(
            "search",
            Box::new(|w| {
                w.search_bar.set_search_mode(true);
                w.search.grab_focus();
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

    // ---- The notes folder --------------------------------------------------------------------

    fn choose_folder(self: &Rc<Self>) {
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

    fn set_notes_dir(self: &Rc<Self>, dir: PathBuf) {
        self.close_note();
        *self.store.borrow_mut() = Some(Store::new(&dir, trash));
        *self.library.borrow_mut() = Library::default();
        self.watch(&dir);
        self.main_stack.set_visible_child_name("notes");
        self.refresh();
        self.select_source(Source::Quick);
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
            }
        });
    }

    /// Reads the folder again and updates everything shown.
    fn refresh(self: &Rc<Self>) {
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
        self.rebuild_sidebar();
        self.rebuild_list();
        self.reload_open_note();
    }

    // ---- Sidebar -----------------------------------------------------------------------------

    fn rebuild_sidebar(self: &Rc<Self>) {
        self.rebuilding.set(true);
        while let Some(child) = self.sidebar.first_child() {
            self.sidebar.remove(&child);
        }
        let lib = self.library.borrow();
        let s = lib.structure();
        let untagged = s.tagged.iter().filter(|n| n.parent() == TAGS_DIR).count();
        let mut sources = Vec::new();
        let mut add = |row: gtk::ListBoxRow, source: Option<Source>| {
            self.sidebar.append(&row);
            sources.push(source);
        };
        add(sidebar_row("document-edit-symbolic", "Quick Notes", Some(s.quick.len())), Some(Source::Quick));
        add(heading_row("Tags"), None);
        add(sidebar_row("view-list-symbolic", "All Tagged", Some(s.tagged.len())), Some(Source::AllTagged));
        add(sidebar_row("text-x-generic-symbolic", "Untagged", Some(untagged)), Some(Source::Untagged));
        for tag in &s.tags {
            let count = s.tagged.iter().filter(|n| paths::tag_of(&n.path) == Some(tag)).count();
            add(sidebar_row("", &format!("# {tag}"), Some(count)), Some(Source::Tag(tag.clone())));
        }
        add(heading_row("Pages"), None);
        for page in &s.pages {
            match page {
                Page::Single(n) => add(
                    sidebar_row("x-office-document-symbolic", &page.name(), None),
                    Some(Source::Page(n.path.clone())),
                ),
                Page::Folder { path, notes } => add(
                    sidebar_row("folder-symbolic", &page.name(), Some(notes.len())),
                    Some(Source::Folder(path.clone())),
                ),
            }
        }
        drop(lib);
        let current = self.source.borrow().clone();
        if let Some(i) = sources.iter().position(|s| s.as_ref() == Some(&current)) {
            self.sidebar.select_row(self.sidebar.row_at_index(i as i32).as_ref());
        }
        *self.sidebar_sources.borrow_mut() = sources;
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
        self.rebuild_list();
        if let Source::Page(path) = source {
            self.open_note(&path, false);
        }
    }

    // ---- Note list ---------------------------------------------------------------------------

    fn rebuild_list(self: &Rc<Self>) {
        self.rebuilding.set(true);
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
                    self.list.append(&row);
                    actions.push(action);
                }
                None
            }
        };
        if let Some(notes) = notes {
            for note in notes.iter().filter(|n| query.is_empty() || folder_tree::matches(n, n.file_name(), &query)) {
                self.list.append(&note_row(note, None, 0));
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
        self.list_title.set_title(&title);
        self.list_title.set_subtitle(&subtitle);
        self.list_page.set_title(&title);
        *self.list_actions.borrow_mut() = actions;
        self.select_open_in_list();
        self.rebuilding.set(false);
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

    fn open_note(self: &Rc<Self>, path: &str, fresh: bool) {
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
        self.set_buffer_text(&text);
        self.show_note_widgets(true);
        self.update_note_title(path, &text);
        let source = fresh || self.prefer_source.get();
        self.switching.set(true);
        self.source_toggle.set_active(source);
        self.switching.set(false);
        if source {
            self.set_source_mode(true);
        } else {
            self.render_note(&text, false);
        }
        self.select_open_in_list();
        self.inner.set_show_content(true);
    }

    /// Saves what is pending and gives the note the name its title asks for. A new note closed
    /// without any change is dropped again.
    fn close_note(self: &Rc<Self>) {
        self.save_now();
        let Some(open) = self.open.borrow_mut().take() else { return };
        let Some(store) = self.store.borrow().clone() else { return };
        let text = store.read(&open.path).unwrap_or_default();
        let result: io::Result<()> = if open.fresh && text == note_text::NEW_NOTE_TEXT {
            store.discard_new(&open.path)
        } else {
            store.rename_to_title(&open.path, open.fresh).map(|_| ())
        };
        if let Err(e) = result {
            self.toast(&format!("Couldn't tidy up the note's name: {e}"));
        }
        self.show_note_widgets(false);
        self.loading.set(true);
        self.source_buffer.set_text("");
        self.loading.set(false);
        self.list.unselect_all();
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

    /// Shows the note rendered. `keep_scroll`: stay where the reader was (after a change).
    fn render_note(self: &Rc<Self>, text: &str, keep_scroll: bool) {
        let Some(store) = self.store.borrow().clone() else { return };
        let Some(path) = self.open.borrow().as_ref().map(|o| o.path.clone()) else { return };
        let scroll = self.rendered_scroll.vadjustment().value();
        while let Some(child) = self.rendered.first_child() {
            self.rendered.remove(&child);
        }
        let w = Rc::downgrade(self);
        let on_link: Rc<dyn Fn(&str)> = Rc::new(move |uri: &str| {
            if let Some(w) = w.upgrade() {
                w.follow_link(uri);
            }
        });
        let w = Rc::downgrade(self);
        let on_task: Rc<dyn Fn(usize, usize)> = Rc::new(move |block, offset| {
            let w = w.clone();
            // The checkbox that called this is replaced while re-rendering: do it afterwards.
            glib::idle_add_local_once(move || {
                if let Some(w) = w.upgrade() {
                    w.toggle_task(block, offset);
                }
            });
        });
        let ctx = Context { store, note_path: path, on_link, on_task };
        let parsed = md::parse(text);
        let mut widgets = Vec::new();
        for (i, block) in parsed.iter().enumerate() {
            let widget = blocks::widget(block, i, &ctx);
            self.rendered.append(&widget);
            widgets.push(widget);
        }
        *self.block_widgets.borrow_mut() = widgets;
        self.rebuild_toc(&parsed);
        self.note_stack.set_visible_child_name("rendered");
        let adj = self.rendered_scroll.vadjustment();
        if keep_scroll {
            glib::idle_add_local_once(move || adj.set_value(scroll));
        } else {
            adj.set_value(0.0);
        }
    }

    fn rebuild_toc(&self, parsed: &[md::Block]) {
        while let Some(child) = self.toc_list.first_child() {
            self.toc_list.remove(&child);
        }
        let entries = toc::of(parsed);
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
        let widgets = self.block_widgets.borrow();
        let Some(widget) = widgets.get(index) else { return };
        if let Some(point) = widget.compute_point(&self.rendered, &gtk::graphene::Point::new(0.0, 0.0)) {
            self.rendered_scroll.vadjustment().set_value((point.y() as f64 - 12.0).max(0.0));
        }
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

    /// Checks or unchecks a task in the note on disk.
    fn toggle_task(self: &Rc<Self>, block: usize, offset: usize) {
        let Some(store) = self.store.borrow().clone() else { return };
        let Some((path, known)) = self.open.borrow().as_ref().map(|o| (o.path.clone(), o.disk.clone())) else { return };
        let Ok(text) = store.read(&path) else { return };
        if text != known {
            // Changed elsewhere since it was shown: show the new version instead of guessing.
            self.reload_open_note();
            self.toast("The note had changed; it is now up to date");
            return;
        }
        let mut parsed = md::parse(&text);
        let Some(toggled) = parsed.get(block).and_then(|b| render::toggle_task(&b.source, offset)) else { return };
        parsed[block].source = toggled;
        let new_text = md::join(&parsed, text.ends_with('\n'));
        match store.save(&path, &new_text) {
            Ok(()) => {
                if let Some(o) = self.open.borrow_mut().as_mut() {
                    o.disk = new_text.clone();
                }
                self.set_buffer_text(&new_text);
                self.render_note(&new_text, true);
            }
            Err(e) => self.toast(&format!("Couldn't save: {e}")),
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
                    self.set_buffer_text(&text);
                    self.render_note(&text, true);
                }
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
            self.note_stack.set_visible_child_name("source");
            self.source_view.grab_focus();
        } else {
            self.save_now();
            let text = self.buffer_text();
            self.render_note(&text, false);
        }
    }

    fn buffer_text(&self) -> String {
        let (start, end) = self.source_buffer.bounds();
        self.source_buffer.text(&start, &end, true).to_string()
    }

    fn set_buffer_text(&self, text: &str) {
        self.loading.set(true);
        self.source_buffer.begin_irreversible_action();
        self.source_buffer.set_text(text);
        self.add_editor_pictures(text);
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

    /// Shows the pictures of the note in the Markdown editor, each at the end of the block that
    /// links it. They are child anchors, which `buffer_text` leaves out, so they never reach the
    /// file. Pictures linked by text typed later show the next time the note is loaded.
    fn add_editor_pictures(&self, text: &str) {
        self.editor_pictures.borrow_mut().clear();
        let Some(store) = self.store.borrow().clone() else { return };
        let Some(path) = self.open.borrow().as_ref().map(|o| o.path.clone()) else { return };
        let mut line = 0;
        for block in md::parse(text) {
            let last = line + block.source.matches('\n').count();
            line += block.line_count();
            let textures: Vec<_> =
                blocks::image_sources(&block).iter().filter_map(|src| blocks::texture(&store, &path, src)).collect();
            let Some(mut iter) = self.source_buffer.iter_at_line(last as i32) else { continue };
            if !iter.ends_line() {
                iter.forward_to_line_end();
            }
            for texture in textures {
                let anchor = self.source_buffer.create_child_anchor(&mut iter);
                let picture = gtk::Picture::for_paintable(&texture);
                picture.set_can_shrink(true);
                picture.set_content_fit(gtk::ContentFit::Contain);
                self.source_view.add_child_at_anchor(&picture, &anchor);
                self.editor_pictures.borrow_mut().push((picture, texture.width(), texture.height()));
            }
        }
        self.fit_editor_pictures();
    }

    /// Sizes the editor's pictures to the editor's width, never larger than they are. A picture
    /// as wide as the text gets a line of its own.
    fn fit_editor_pictures(&self) {
        let width = self.source_view.width();
        self.editor_width.set(width);
        let room = width - self.source_view.left_margin() - self.source_view.right_margin() - 8;
        let room = if room > 50 { room } else { 600 };
        for (picture, w, h) in self.editor_pictures.borrow().iter() {
            let fit = (*w).min(room).max(1);
            picture.set_size_request(fit, (fit as i64 * *h as i64 / (*w).max(1) as i64) as i32);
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
        let text = self.buffer_text();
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
            self.replace_buffer_keeping_cursor(&theirs);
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
            Source::Quick => String::new(),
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
                if matches!(*self.source.borrow(), Source::Page(_)) {
                    self.select_source(Source::Quick);
                }
                self.refresh();
                self.open_note(&path, true);
            }
            Err(e) => self.toast(&format!("Couldn't create the note: {e}")),
        }
    }

    fn delete_note(self: &Rc<Self>) {
        let Some(path) = self.open.borrow().as_ref().map(|o| o.path.clone()) else { return };
        let dialog = adw::AlertDialog::new(
            Some("Move Note to Trash?"),
            Some(
                "The note and the pictures only it uses go to the trash. The Nextcloud client then removes them from the server too.",
            ),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Move to Trash")]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        let w = self.clone();
        dialog.connect_response(None, move |_, response| {
            if response != "delete" {
                return;
            }
            w.save_now();
            w.open.borrow_mut().take();
            w.show_note_widgets(false);
            let Some(store) = w.store.borrow().clone() else { return };
            match store.delete(&path) {
                Ok(()) => w.toast("Moved to the trash"),
                Err(e) => w.toast(&format!("Couldn't delete: {e}")),
            }
            if matches!(*w.source.borrow(), Source::Page(_)) {
                *w.source.borrow_mut() = Source::Quick;
            }
            w.refresh();
        });
        dialog.present(Some(&self.window));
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

    fn toast(&self, text: &str) {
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
fn format_time(millis: i64) -> String {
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
