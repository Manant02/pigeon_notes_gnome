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
- **Block-hybrid editor**, like the phone's: the note stays rendered, and the block you click turns
  into its Markdown for editing, with the cursor where you clicked. Enter splits a paragraph,
  continues a list or quote (and leaves it on an empty item), and gets out of a code block after
  its closing fence; Backspace at the start of a block joins it to the one above; Up and Down move
  between blocks; Escape stops editing; Ctrl+Z and Ctrl+Shift+Z undo and redo across blocks. Only
  the block you edit changes, so notes stay as written. Ctrl+E switches to a plain Markdown editor
  for the whole note and back. Everything is saved as you type.
- **New notes** (Ctrl+N) start as `# New Note` with the title selected; when a note is closed its
  file name follows its title, exactly as on the phone, and a new note closed unchanged is dropped
  again.
- **Never loses text.** Saves go to a temporary file that is then renamed over the note. If a note
  changes on disk while it is being edited (the Nextcloud client brought a newer version), the
  newer version stays and the text being edited is saved as a `Name (conflict …).md` copy next to
  it. Deleting moves a note to the desktop's trash.

## Planned

- In the block being edited, hiding the Markdown syntax around the cursor like the phone does (its
  `InlineStyler`); for now the whole block shows as Markdown, highlighted.
- Typeset LaTeX (`$…$`, `$$…$$`); the formulas are shown as written for now.
- Moving notes between tiers (tagging), page folders and tags management, pasting pictures.
- Optionally syncing with Nextcloud directly (WebDAV), for computers without the desktop client.

## Install

Once, in a terminal:

```bash
wget -qO- https://raw.githubusercontent.com/Manant02/pigeon_notes_gnome/main/install.sh | bash
```

This puts the app in `~/.local/bin` and adds it to the app grid; no root needed. Built on Ubuntu
26.04 for its GTK 4 and libadwaita.

On first start the app uses `~/Nextcloud/Notes` if it exists, otherwise it asks for the folder
(main menu → Choose Notes Folder…). The choice is kept in `~/.config/pigeon-notes/settings.json`.

Keyboard: Ctrl+N new note, Ctrl+E whole-note Markdown editor / back, Ctrl+Z / Ctrl+Shift+Z undo /
redo, Escape stop editing a block, Ctrl+F search, Ctrl+T contents, Ctrl+W close, Ctrl+Q quit.

To remove it: `rm ~/.local/bin/pigeon-notes ~/.local/share/applications/ch.antoinette.PigeonNotes.desktop
~/.local/share/icons/hicolor/scalable/apps/ch.antoinette.PigeonNotes.svg
~/.local/share/metainfo/ch.antoinette.PigeonNotes.metainfo.xml` (and `~/.config/pigeon-notes`).

## Updates

Every push to `main` builds the app on Ubuntu 26.04 in GitHub Actions
([build.yml](.github/workflows/build.yml)) and publishes it as a release `build-<n>` (n = the
number of commits, the app's version is `0.1.<n>`). The installed app looks for a newer release
shortly after it starts and every three hours, downloads it, checks it against GitHub's SHA-256,
and replaces itself; a banner then offers **Restart**. Main menu → Check for Updates looks right
away. Only a copy installed in `~/.local` updates itself; one started from a build folder doesn't.

## Building

Rust (stable) and the GTK 4, libadwaita and GtkSourceView 5 development packages (GTK ≥ 4.14,
libadwaita ≥ 1.5):

```bash
sudo apt install libgtk-4-dev libadwaita-1-dev libgtksourceview-5-dev   # Debian, Ubuntu
sudo dnf install gtk4-devel libadwaita-devel gtksourceview5-devel       # Fedora
cargo run -p pigeon-notes      # build and start the app
cargo test --workspace         # unit tests
scripts/package.sh             # the release archive, as CI publishes it
```

## Code layout

```
core/   pigeon-core: no GTK, unit-tested
  src/paths.rs          the folder layout: Pages/, Tags/, Name.assets/, links
  src/note_text.rs      titles, previews and file names (port of the Android app's NoteText)
  src/library.rs        reading the folder: notes, folders, the three tiers
  src/folder_tree.rs    a page folder as a tree, search, breadcrumbs
  src/store.rs          saving, creating, renaming, moving and deleting notes with their assets
  src/editor.rs         the hybrid editor's document: Enter, Backspace, undo (port of DocumentModel)
  src/update.rs         choosing and installing a newer build
  src/markdown/         whole-line blocks (port of BlockParser), rendering model, contents
app/    pigeon-notes: the GTK app
  src/window.rs         the window: tiers, note list, the open note, file watching, saving
  src/editor.rs         the block-hybrid editor: rendered blocks, one edited as Markdown
  src/blocks.rs         a note's blocks as widgets
  src/picture.rs        a picture that fits the column
  src/markup.rs         styled text as Pango markup
  src/update.rs         checking for, downloading and restarting into updates
data/   desktop file, icon, metainfo
install.sh              first install (later ones are done by the app)
scripts/package.sh      builds the release archive
```

The logic that decides file names and what happens to assets is ported from the Android app,
tests included, so both apps treat the shared folder the same way. When one changes, the other
should follow.
