# Pigeon Notes for GNOME

The desktop companion of [Pigeon Notes](https://github.com/manant02/pigeon_notes), the Android app:
a native GNOME app (GTK 4, libadwaita) for the same Markdown notes, laid out the same way.

- **Works on the local notes folder.** The Nextcloud desktop client keeps `~/Nextcloud/Notes` in
  sync; the app reads and writes the files there and never talks to the server itself. Changes
  made elsewhere (the phone, Obsidian, a text editor) show up as soon as the file changes on disk.
- **Three tiers of notes** like on the phone: quick notes, pages (single files or folders of notes,
  shown as a tree with a breadcrumb) and tagged notes. See the Android app's README for the folder
  layout; both apps follow the same rules.
- **Rendered Markdown**: headings, lists, task lists (the checkboxes can be ticked), tables, code
  with syntax highlighting, quotes and GitHub alerts, pictures from `Name.assets/`, links (web
  links, relative links to other notes and `[[wiki links]]`) and a table of contents.
- **Editing** in a Markdown editor (Ctrl+E) with autosave. New notes (Ctrl+N) start as `# New
  Note` with the title selected; when a note is closed its file name follows its title, exactly as
  on the phone, and a new note closed unchanged is dropped again.
- **Never loses text.** Saves go to a temporary file that is then renamed over the note. If a note
  changes on disk while it is being edited (the Nextcloud client brought a newer version), the
  newer version stays and the text being edited is saved as a `Name (conflict …).md` copy next to
  it. Deleting moves a note to the desktop's trash.

## Planned

- The block-hybrid editor of the Android app: the note stays rendered and only the block being
  edited turns into Markdown. The core already has the block parser it needs.
- Typeset LaTeX (`$…$`, `$$…$$`); the formulas are shown as written for now.
- Moving notes between tiers (tagging), page folders and tags management, pasting pictures.
- Optionally syncing with Nextcloud directly (WebDAV), for computers without the desktop client.

## Install

Each push to `main` publishes a Flatpak bundle on the repo's Releases page. It needs Flathub for
the GNOME runtime:

```bash
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --user pigeon-notes-0.1.<n>.flatpak
flatpak run ch.antoinette.PigeonNotes
```

On first start the app uses `~/Nextcloud/Notes` if it exists, otherwise it asks for the folder
(main menu → Choose Notes Folder…). The choice is kept in `~/.config/pigeon-notes/settings.json`
(inside the Flatpak: `~/.var/app/ch.antoinette.PigeonNotes/config/pigeon-notes/settings.json`).

Keyboard: Ctrl+N new note, Ctrl+E edit Markdown / show rendered, Ctrl+F search, Ctrl+T contents,
Ctrl+W close, Ctrl+Q quit.

## Building

Rust (stable) and the GTK 4, libadwaita and GtkSourceView 5 development packages (GTK ≥ 4.14,
libadwaita ≥ 1.5):

```bash
sudo apt install libgtk-4-dev libadwaita-1-dev libgtksourceview-5-dev   # Debian, Ubuntu
sudo dnf install gtk4-devel libadwaita-devel gtksourceview5-devel       # Fedora
cargo run -p pigeon-notes      # build and start the app
cargo test --workspace         # unit tests
flatpak-builder --user --install --force-clean flatpak-build ch.antoinette.PigeonNotes.json
```

## Code layout

```
core/   pigeon-core: no GTK, unit-tested
  src/paths.rs          the folder layout: Pages/, Tags/, Name.assets/, links
  src/note_text.rs      titles, previews and file names (port of the Android app's NoteText)
  src/library.rs        reading the folder: notes, folders, the three tiers
  src/folder_tree.rs    a page folder as a tree, search, breadcrumbs
  src/store.rs          saving, creating, renaming, moving and deleting notes with their assets
  src/markdown/         whole-line blocks (port of BlockParser), rendering model, contents
app/    pigeon-notes: the GTK app
  src/window.rs         the window: tiers, note list, the open note, file watching, saving
  src/blocks.rs         a note's blocks as widgets
  src/markup.rs         styled text as Pango markup
data/   desktop file, icon, metainfo
```

The logic that decides file names and what happens to assets is ported from the Android app,
tests included, so both apps treat the shared folder the same way. When one changes, the other
should follow.
