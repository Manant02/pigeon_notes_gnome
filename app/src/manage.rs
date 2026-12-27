//! Sorting notes: tagging them, moving them to pages and the archive, and making, renaming and
//! removing pages and tags. The menus of notes, pages and tags lead here.

use crate::tiles::accent_class;
use crate::window::{Source, Window};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use pigeon_core::note_text;
use pigeon_core::page_prefs::{Accent, PagePrefs};
use pigeon_core::paths::{self, ARCHIVE_DIR, PAGES_DIR, TAGS_DIR};
use pigeon_core::store::{FolderDeletion, Store};
use std::io;
use std::rc::Rc;

/// A menu item that calls `win.<action>` with two strings.
fn item(label: &str, action: &str, a: &str, b: &str) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(label), None);
    item.set_action_and_target_value(Some(&format!("win.{action}")), Some(&(a, b).to_variant()));
    item
}

impl Window {
    pub(crate) fn add_manage_actions(self: &Rc<Self>) {
        type Run = fn(&Rc<Window>, &str, &str);
        let actions: [(&str, Run); 12] = [
            ("open-path", |w, p, _| w.open_from(p)),
            ("move-note", |w, p, to| w.move_note(p, to)),
            ("tag-new", |w, p, _| w.new_folder(TAGS_DIR, Some(p.to_string()))),
            ("page-new", |w, p, _| w.new_folder(PAGES_DIR, Some(p.to_string()))),
            ("trash-path", |w, p, _| w.ask_delete(p)),
            ("folder-new", |w, parent, _| w.new_folder(parent, None)),
            ("folder-rename", |w, p, _| w.rename_folder(p)),
            ("folder-delete", |w, p, _| w.delete_folder(p)),
            ("page-create", |w, _, _| w.new_page()),
            ("page-first", |w, p, _| w.shift_page(p, isize::MIN)),
            ("page-earlier", |w, p, _| w.shift_page(p, -1)),
            ("page-later", |w, p, _| w.shift_page(p, 1)),
        ];
        for (name, run) in actions {
            let a = gio::SimpleAction::new(name, Some(glib::VariantTy::new("(ss)").unwrap()));
            let w = self.clone();
            a.connect_activate(move |_, target| {
                if let Some((x, y)) = target.and_then(|t| t.get::<(String, String)>()) {
                    run(&w, &x, &y);
                }
            });
            self.window.add_action(&a);
        }
    }

    // ---- menus ------------------------------------------------------------------------------

    /// Where a note can go: another tier, a tag, a page folder.
    fn move_sections(&self, path: &str) -> gio::Menu {
        let lib = self.library();
        let s = lib.structure();
        let here = paths::parent(path);
        let menu = gio::Menu::new();
        let tags = gio::Menu::new();
        let existing = gio::Menu::new();
        for t in &s.tags {
            let to = format!("{TAGS_DIR}/{t}");
            if to != here {
                existing.append_item(&item(t, "move-note", path, &to));
            }
        }
        if here != TAGS_DIR {
            existing.append_item(&item("Untagged", "move-note", path, TAGS_DIR));
        }
        tags.append_section(None, &existing);
        let new = gio::Menu::new();
        new.append_item(&item("New Tag…", "tag-new", path, ""));
        tags.append_section(None, &new);
        menu.append_submenu(Some("Tag"), &tags);

        let pages = gio::Menu::new();
        let existing = gio::Menu::new();
        for f in lib.page_folders() {
            let to = format!("{PAGES_DIR}/{f}");
            if to != here {
                existing.append_item(&item(&f.replace('/', " / "), "move-note", path, &to));
            }
        }
        pages.append_section(None, &existing);
        let new = gio::Menu::new();
        if here != PAGES_DIR {
            new.append_item(&item("Its Own Page", "move-note", path, PAGES_DIR));
        }
        new.append_item(&item("New Page Folder…", "page-new", path, ""));
        pages.append_section(None, &new);
        menu.append_submenu(Some("Move to Page"), &pages);
        if !here.is_empty() {
            menu.append_item(&item(
                if here == ARCHIVE_DIR { "Restore to Quick Notes" } else { "Move to Quick Notes" },
                "move-note",
                path,
                "",
            ));
        }
        if here != ARCHIVE_DIR {
            menu.append_item(&item("Archive", "move-note", path, ARCHIVE_DIR));
        }
        menu
    }

    pub(crate) fn note_menu(&self, path: &str) -> gio::Menu {
        let menu = gio::Menu::new();
        let open = gio::Menu::new();
        open.append_item(&item("Open", "open-path", path, ""));
        menu.append_section(None, &open);
        menu.append_section(None, &self.move_sections(path));
        let last = gio::Menu::new();
        last.append_item(&item("Move to Trash…", "trash-path", path, ""));
        menu.append_section(None, &last);
        menu
    }

    /// The menu of the open note, in the header bar.
    pub(crate) fn open_note_menu(&self) -> gio::Menu {
        let menu = gio::Menu::new();
        if let Some(path) = self.open_path() {
            menu.append_section(None, &self.move_sections(&path));
        }
        let files = gio::Menu::new();
        files.append(Some("Open in Text Editor"), Some("win.open-external"));
        files.append(Some("Show in Files"), Some("win.show-in-files"));
        menu.append_section(None, &files);
        let last = gio::Menu::new();
        last.append(Some("Move to Trash…"), Some("win.delete-note"));
        menu.append_section(None, &last);
        menu
    }

    pub(crate) fn show_menu(&self, menu: &gio::Menu, at: &gtk::Widget, x: f64, y: f64) {
        popup(&self.menu_at(menu, at, x, y));
    }

    /// A menu to show at a point of `at`.
    fn menu_at(&self, menu: &gio::Menu, at: &gtk::Widget, x: f64, y: f64) -> gtk::PopoverMenu {
        let popover = gtk::PopoverMenu::from_model(Some(menu));
        // On the window, not on `at`: that may be rebuilt while the menu is open.
        let parent: gtk::Widget = self.window.content().unwrap_or(at.clone());
        let point = at.compute_point(&parent, &gtk::graphene::Point::new(x as f32, y as f32));
        let point = point.unwrap_or(gtk::graphene::Point::zero());
        popover.set_parent(&parent);
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1)));
        popover.connect_closed(|p| {
            let p = p.clone();
            // After the chosen item's action has run.
            glib::idle_add_local_once(move || p.unparent());
        });
        popover
    }

    /// A page's menu: its colour, its place, and what can be done with the note or folder.
    pub(crate) fn show_page_menu(self: &Rc<Self>, path: &str, at: &gtk::Widget, x: f64, y: f64) {
        let menu = gio::Menu::new();
        let colors = gio::Menu::new();
        let custom = gio::MenuItem::new(None, None);
        custom.set_attribute_value("custom", Some(&"colors".to_variant()));
        colors.append_item(&custom);
        menu.append_section(Some("Colour"), &colors);
        let order = gio::Menu::new();
        order.append_item(&item("Move to Front", "page-first", path, ""));
        order.append_item(&item("Move Forward", "page-earlier", path, ""));
        order.append_item(&item("Move Back", "page-later", path, ""));
        menu.append_section(None, &order);
        if paths::is_note(path) {
            menu.append_section(None, &self.note_menu(path));
        } else {
            let folder = gio::Menu::new();
            folder.append_item(&item("New Folder Inside…", "folder-new", path, ""));
            folder.append_item(&item("Rename…", "folder-rename", path, ""));
            folder.append_item(&item("Delete…", "folder-delete", path, ""));
            menu.append_section(None, &folder);
        }
        let popover = self.menu_at(&menu, at, x, y);
        let grid = gtk::Grid::builder().row_spacing(4).column_spacing(4).build();
        grid.set_margin_start(8);
        grid.set_margin_end(8);
        let current = self.prefs().accent(path);
        for (i, accent) in Accent::ALL.into_iter().enumerate() {
            let b = gtk::Button::builder().tooltip_text(accent.label()).build();
            b.add_css_class("swatch");
            b.add_css_class(&format!("swatch-{}", accent.label().to_lowercase()));
            if accent == current {
                b.set_icon_name("object-select-symbolic");
            }
            let (w, path, p) = (self.clone(), path.to_string(), popover.clone());
            b.connect_clicked(move |_| {
                p.popdown();
                w.change_prefs(|prefs| prefs.set_accent(&path, accent));
            });
            grid.attach(&b, i as i32 % 5, i as i32 / 5, 1, 1);
        }
        popover.add_child(&grid, "colors");
        popup(&popover);
    }

    pub(crate) fn show_tag_menu(&self, tag: &str, at: &gtk::Widget, x: f64, y: f64) {
        let path = format!("{TAGS_DIR}/{tag}");
        let menu = gio::Menu::new();
        menu.append_item(&item("Rename…", "folder-rename", &path, ""));
        menu.append_item(&item("Delete…", "folder-delete", &path, ""));
        self.show_menu(&menu, at, x, y);
    }

    /// The menu of a folder inside a page folder.
    pub(crate) fn show_folder_menu(&self, path: &str, at: &gtk::Widget, x: f64, y: f64) {
        let menu = gio::Menu::new();
        menu.append_item(&item("New Folder Inside…", "folder-new", path, ""));
        menu.append_item(&item("Rename…", "folder-rename", path, ""));
        menu.append_item(&item("Delete…", "folder-delete", path, ""));
        self.show_menu(&menu, at, x, y);
    }

    // ---- colours and order ------------------------------------------------------------------

    pub(crate) fn change_prefs(self: &Rc<Self>, change: impl FnOnce(&mut PagePrefs)) {
        let Some(store) = self.store() else { return };
        match PagePrefs::update(&store, change) {
            Ok(_) => self.refresh(),
            Err(e) => self.toast(&format!("Couldn't store the pages' colours and order: {e}")),
        }
    }

    pub(crate) fn place_page(self: &Rc<Self>, page: &str, before: Option<&str>) {
        let shown = self.page_paths();
        self.change_prefs(|p| p.place(&shown, page, before));
    }

    /// Moves a page by a number of places; `isize::MIN`: to the front.
    fn shift_page(self: &Rc<Self>, page: &str, by: isize) {
        let shown = self.page_paths();
        let Some(at) = shown.iter().position(|p| p == page) else { return };
        let to = (at as isize).saturating_add(by).clamp(0, shown.len() as isize - 1) as usize;
        let rest: Vec<&String> = shown.iter().filter(|p| *p != page).collect();
        let before = rest.get(to).map(|p| p.to_string());
        self.place_page(page, before.as_deref());
    }

    fn page_paths(&self) -> Vec<String> {
        self.structure().pages.iter().map(|p| p.path().to_string()).collect()
    }

    // ---- notes ------------------------------------------------------------------------------

    /// Moves a note into the folder `to` (`""`: the quick notes). An open note stays open.
    pub(crate) fn move_note(self: &Rc<Self>, path: &str, to: &str) {
        let Some(store) = self.store() else { return };
        let was_open = self.open_path().as_deref() == Some(path);
        // Closing saves the note and may give it another name.
        let path = if was_open { self.close_note().unwrap_or(path.to_string()) } else { path.to_string() };
        if paths::parent(&path) == to {
            return;
        }
        let page = paths::parent(&path) == PAGES_DIR;
        match store.move_note(&path, Some(to), None) {
            Ok(moved) => {
                if page {
                    let _ = PagePrefs::update(&store, |p| p.renamed(&path, None));
                }
                let gone = self.source() == Source::Page(path.clone());
                self.refresh();
                match (was_open, gone) {
                    // Its page is no longer there: shown where it is now.
                    (true, true) => self.open_from(&moved),
                    (true, false) => self.open_note(&moved, false),
                    (false, true) => self.set_source(Source::Home),
                    _ => {}
                }
                let place = match to {
                    "" => "Quick Notes".to_string(),
                    ARCHIVE_DIR => "the archive".into(),
                    TAGS_DIR => "Untagged".into(),
                    PAGES_DIR => "Pages".into(),
                    _ => format!("“{}”", paths::name(to)),
                };
                self.toast(&format!("Moved to {place}"));
            }
            Err(e) => self.toast(&format!("Couldn't move the note: {e}")),
        }
    }

    // ---- pages and tags ---------------------------------------------------------------------

    /// Asks for a name. `taken`: names that exist already.
    fn ask_name(
        &self,
        heading: &str,
        confirm: &str,
        initial: &str,
        taken: Vec<String>,
        done: impl Fn(String) + 'static,
    ) {
        let entry = adw::EntryRow::builder().title("Name").text(initial).activates_default(true).build();
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
        list.add_css_class("boxed-list");
        list.append(&entry);
        let hint = gtk::Label::builder().xalign(0.0).visible(false).build();
        hint.add_css_class("error");
        hint.add_css_class("caption");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.append(&list);
        content.append(&hint);
        let dialog = adw::AlertDialog::builder().heading(heading).extra_child(&content).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("ok", confirm)]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        let initial = initial.to_string();
        let check = {
            let dialog = dialog.clone();
            move |e: &adw::EntryRow| {
                let name = note_text::sanitize_file_name(e.text().trim());
                let exists = name != initial && taken.iter().any(|t| t.to_lowercase() == name.to_lowercase());
                hint.set_text("There is one with that name already");
                hint.set_visible(exists);
                let empty = e.text().trim().is_empty() || e.text().trim().starts_with('.');
                dialog.set_response_enabled("ok", !empty && !exists);
            }
        };
        check(&entry);
        entry.connect_changed(check);
        let e = entry.clone();
        dialog.connect_response(Some("ok"), move |_, _| done(e.text().trim().to_string()));
        dialog.present(Some(&self.window));
        entry.grab_focus();
    }

    /// Asks for the name of a new folder in `parent` (a tag, a page folder or a folder inside
    /// one), makes it and moves `note` there.
    pub(crate) fn new_folder(self: &Rc<Self>, parent: &str, note: Option<String>) {
        let heading = match parent {
            TAGS_DIR => "New Tag",
            PAGES_DIR => "New Page Folder",
            _ => "New Folder",
        };
        let (w, parent) = (self.clone(), parent.to_string());
        let taken = self.names_in(&parent);
        self.ask_name(heading, "Create", "", taken, move |name| {
            let Some(store) = w.store() else { return };
            match store.create_folder(&parent, &name) {
                Ok(Some(path)) => {
                    w.refresh();
                    if let Some(n) = &note {
                        w.move_note(n, &path);
                    }
                }
                Ok(None) => w.toast("There is one with that name already"),
                Err(e) => w.toast(&format!("Couldn't create it: {e}")),
            }
        });
    }

    /// The names of the pages, tags or folders in `parent`.
    fn names_in(&self, parent: &str) -> Vec<String> {
        let lib = self.library();
        let folders = lib.folders.iter().filter(|f| paths::parent(f) == parent).map(|f| paths::name(f).to_string());
        let notes = lib.notes.iter().filter(|n| n.parent() == parent).map(|n| n.file_name().to_string());
        folders.chain(notes).collect()
    }

    /// Asks what kind of page to make, and its name.
    pub(crate) fn new_page(self: &Rc<Self>) {
        let dialog = adw::AlertDialog::new(Some("New Page"), None);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
        list.add_css_class("boxed-list");
        for (title, subtitle, icon) in [
            ("Single Page", "One note, opened right away", "x-office-document-symbolic"),
            ("Page Folder", "A folder holding several notes", "folder-symbolic"),
        ] {
            let row = adw::ActionRow::builder().title(title).subtitle(subtitle).activatable(true).build();
            row.add_prefix(&gtk::Image::from_icon_name(icon));
            list.append(&row);
        }
        dialog.set_extra_child(Some(&list));
        dialog.add_response("cancel", "Cancel");
        dialog.set_close_response("cancel");
        let (w, d) = (self.clone(), dialog.clone());
        list.connect_row_activated(move |_, row| {
            d.close();
            if row.index() == 1 {
                w.new_folder(PAGES_DIR, None);
                return;
            }
            let win = w.clone();
            w.ask_name("New Page", "Create", "", w.names_in(PAGES_DIR), move |name| {
                let Some(store) = win.store() else { return };
                win.close_note();
                let now = chrono::Local::now().naive_local();
                match store.create(PAGES_DIR, Some(&name), &format!("# {name}\n"), now) {
                    Ok(path) => {
                        win.refresh();
                        win.open_from(&path);
                        win.focus_end();
                    }
                    Err(e) => win.toast(&format!("Couldn't create the page: {e}")),
                }
            });
        });
        dialog.present(Some(&self.window));
    }

    fn rename_folder(self: &Rc<Self>, path: &str) {
        let (w, path) = (self.clone(), path.to_string());
        let heading = if paths::parent(&path) == TAGS_DIR { "Rename Tag" } else { "Rename Folder" };
        let taken = self.names_in(paths::parent(&path));
        let old = paths::name(&path).to_string();
        self.ask_name(heading, "Rename", &old, taken, move |name| {
            let Some(store) = w.store() else { return };
            // A note in the folder that is open moves along.
            let inside = w.open_path().filter(|p| p.starts_with(&format!("{path}/")));
            let reopen = inside.and_then(|_| w.close_note());
            match store.rename_folder(&path, &name) {
                Ok(new) => {
                    let moved = |p: &str| p.strip_prefix(&path).map(|rest| format!("{new}{rest}"));
                    if paths::parent(&path) == PAGES_DIR {
                        let _ = PagePrefs::update(&store, |p| p.renamed(&path, Some(&new)));
                    }
                    w.folder_renamed(&path, &new);
                    w.refresh();
                    if let Some(p) = reopen {
                        w.open_note(&moved(&p).unwrap_or(p), false);
                    }
                }
                Err(e) => w.toast(&format!("Couldn't rename it: {e}")),
            }
        });
    }

    /// Deletes a page folder or tag, which only works on empty ones: notes are never deleted along.
    fn delete_folder(self: &Rc<Self>, path: &str) {
        let Some(store) = self.store() else { return };
        match store.delete_folder(path) {
            Ok(FolderDeletion::Deleted) => {
                if paths::parent(path) == PAGES_DIR {
                    let _ = PagePrefs::update(&store, |p| p.renamed(path, None));
                }
                let shown = match self.source() {
                    Source::Folder(f) => f == path,
                    Source::Tag(t) => format!("{TAGS_DIR}/{t}") == path,
                    _ => false,
                };
                if shown {
                    self.set_source(Source::Home);
                }
                self.refresh();
                self.toast(&format!("“{}” deleted", paths::name(path)));
            }
            Ok(FolderDeletion::NotEmpty { remaining }) => {
                let some: Vec<String> = remaining.iter().take(8).map(|f| format!("• {f}")).collect();
                let more = remaining.len().saturating_sub(8);
                let more = if more > 0 { format!("\n…and {more} more") } else { String::new() };
                let dialog = adw::AlertDialog::new(
                    Some(&format!("“{}” Isn't Empty", paths::name(path))),
                    Some(&format!("Move or delete what is in it first:\n\n{}{more}", some.join("\n"))),
                );
                dialog.add_response("ok", "OK");
                dialog.present(Some(&self.window));
            }
            Err(e) => self.toast(&format!("Couldn't delete it: {e}")),
        }
    }

    pub(crate) fn ask_delete(self: &Rc<Self>, path: &str) {
        let dialog = adw::AlertDialog::new(
            Some("Move Note to Trash?"),
            Some(
                "The note and the pictures only it uses go to the trash. They are then removed from the server and your other devices too.",
            ),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Move to Trash")]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        let (w, path) = (self.clone(), path.to_string());
        dialog.connect_response(Some("delete"), move |_, _| {
            if w.open_path().as_deref() == Some(path.as_str()) {
                w.let_go_of_note();
            }
            let Some(store) = w.store() else { return };
            if let Err(e) = remove(&store, &path) {
                w.toast(&format!("Couldn't delete: {e}"));
            } else {
                w.toast("Moved to the trash");
            }
            if w.source() == Source::Page(path.clone()) {
                w.set_source(Source::Home);
            }
            w.refresh();
        });
        dialog.present(Some(&self.window));
    }
}

/// Shows a menu that was just made. Its separators have no size before their style is known, so
/// it is measured anew once it is there; else its last item is cut off.
fn popup(popover: &gtk::PopoverMenu) {
    popover.connect_map(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || {
            p.queue_resize();
            p.present();
        });
    });
    popover.popup();
}

fn remove(store: &Store, path: &str) -> io::Result<()> {
    store.delete(path)?;
    if paths::parent(path) == PAGES_DIR {
        let _ = PagePrefs::update(store, |p| p.renamed(path, None));
    }
    Ok(())
}

/// The class that shows `accent` on a widget, in place of another one it may have.
pub(crate) fn set_accent(widget: &impl IsA<gtk::Widget>, accent: Accent) {
    for a in Accent::ALL {
        widget.remove_css_class(&accent_class(a));
    }
    if accent != Accent::Default {
        widget.add_css_class(&accent_class(accent));
    }
}
