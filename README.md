# Pigeon Notes for GNOME

The desktop companion of [Pigeon Notes](https://github.com/manant02/pigeon_notes), the Android app:
a native GNOME app (GTK 4, libadwaita) for the same Markdown notes, laid out the same way.

- **Works on the local notes folder.** The Nextcloud desktop client keeps `~/Nextcloud/Notes` in
  sync, and the app reads and writes the files there. Changes made elsewhere (the phone, Obsidian, a
  text editor) show up as soon as the file changes on disk.
- **Or syncs with Nextcloud itself**, for computers without the desktop client (Preferences →
  Nextcloud); see below.
- **Home**, at the top of the sidebar, shows everything at once like the phone's home screen: the
  quick notes on the left, the pages as tiles on the right, and below them the tagged notes with a
  row of tags to filter them by.
- **Three tiers of notes** like on the phone: quick notes, pages (single files or folders of notes,
  shown as a tree with a breadcrumb) and tagged notes. See the Android app's README for the folder
  layout; both apps follow the same rules. Right-click a note, page or tag to move, rename, archive
  or delete it, or drag a note onto a tag or folder.
- **Page colours and order.** Right-click a page to give it a colour, and drag the tiles to sort
  them. Both are kept in `_pigeon.json` in the notes folder, so all devices show the pages alike.
- **What you see is what you edit**, like in Typora: the note is always shown the way it is meant to
  look, and can be edited anywhere. The Markdown syntax is hidden and shows only right where the
  cursor is. Headings, lists, task lists, quotes and GitHub alerts, tables (edited cell by cell),
  code with syntax highlighting, typeset LaTeX (`$…$`, `$$…$$`), highlights, pictures, links (Ctrl+Click
  opens them: web links, relative links to other notes and `[[wiki links]]`) and a table of contents.
  Only what you edit changes in the file. Ctrl+E switches to the plain Markdown and back.
  Everything is saved as you type.
- **Pictures** can be pasted from the clipboard, dropped onto the note or picked from a file. They
  are stored in `Name.assets/` next to the note, as on the phone. Text pasted from a web page keeps
  its looks as Markdown.
- **New notes** (Ctrl+N) start as `# New Note` with the title selected; when a note is closed its
  file name follows its title, exactly as on the phone, and a new note closed unchanged is dropped
  again.
- **Never loses text.** Saves go to a temporary file that is then renamed over the note. If a note
  changes on disk while it is being edited (a sync brought a newer version), the newer version stays
  and the text being edited is saved as a `Name (conflict …).md` copy next to it. Deleting moves a
  note to the desktop's trash.

## Install

Once, in a terminal:

```bash
wget -qO- https://raw.githubusercontent.com/Manant02/pigeon_notes_gnome/main/install.sh | bash
```

This puts the app in `~/.local/bin` and adds it to the app grid; no root needed. Built on Ubuntu
26.04 for its GTK 4 and libadwaita.

On first start the app uses `~/Nextcloud/Notes` if it exists, otherwise it asks for the folder
(main menu → Preferences). The choice is kept in `~/.config/pigeon-notes/settings.json`.

To remove it: `rm ~/.local/bin/pigeon-notes ~/.local/share/applications/ch.antoinette.PigeonNotes.desktop
~/.local/share/icons/hicolor/scalable/apps/ch.antoinette.PigeonNotes.svg
~/.local/share/metainfo/ch.antoinette.PigeonNotes.metainfo.xml` (and `~/.config/pigeon-notes`).

## Keyboard

| | |
| --- | --- |
| Ctrl+N, Ctrl+W, Ctrl+Q | New note, close, quit |
| Alt+Home | Home |
| Ctrl+F, Ctrl+H | Find, find and replace in the note |
| Ctrl+Shift+F | Search the notes |
| Ctrl+Shift+1 | Table of contents |
| Ctrl+E or Ctrl+/ | Plain Markdown and back |
| Ctrl+, | Preferences |
| Ctrl+1 … Ctrl+6, Ctrl+0 | Heading, paragraph |
| Ctrl+= and Ctrl+- | Larger and smaller heading |
| Ctrl+B, Ctrl+I, Ctrl+U | Bold, italic, underline |
| Alt+Shift+5, Ctrl+Shift+H, Ctrl+Shift+` | Strikethrough, highlight, code |
| Ctrl+K, Ctrl+T, Ctrl+Shift+I | Link, table, picture |
| Ctrl+Shift+], Ctrl+Shift+[, Ctrl+Shift+X | Bulleted, numbered and task list |
| Ctrl+Shift+Q, Ctrl+Shift+K, Ctrl+Shift+M | Quote, code block, formula block |
| Ctrl+\\ | Clear formatting |
| Ctrl+Shift+V | Paste as plain text |
| Ctrl+Z, Ctrl+Shift+Z | Undo, redo |

## Syncing without the desktop client

Preferences → Nextcloud asks for the server's address and signs in with the browser; the app only
ever gets an app password, which it keeps in the desktop's keyring. A folder that the desktop client
already syncs is refused, as two programs would get in each other's way.

It syncs when the app starts, a few seconds after a change, on coming back to the window, every five
minutes and once more on closing. The rules are the Android app's: only folders whose ETag changed
are looked at, uploads never overwrite a newer version on the server, and a note that changed on both
sides is kept twice (a `(conflict …)` copy). What was deleted on the server goes to the trash here,
except notes that changed here since. If most of the notes would be deleted on either side, the app
asks first. What was last synced is noted in `~/.local/share/pigeon-notes/sync.json`.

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
  src/page_prefs.rs     colours and order of the pages, shared with the phone (_pigeon.json)
  src/editor.rs         how blocks split, join and leave empty lines (port of DocumentModel)
  src/live.rs           what the keys do in the live editor, where the syntax is hidden
  src/commands.rs       bold, headings, lists and the other formatting commands
  src/history.rs        undo and redo
  src/clip.rs           Markdown to and from the clipboard's HTML
  src/sync/             syncing with Nextcloud: WebDAV and sign-in, the decision per file, the pass
  src/update.rs         choosing and installing a newer build
  src/markdown/         whole-line blocks (port of BlockParser), their looks, tables, contents
app/    pigeon-notes: the GTK app
  src/window.rs         the window: sidebar, note list, the open note, file watching, saving
  src/home.rs           the Home tab
  src/tiles.rs          tiles of notes and pages, and how they are laid out
  src/manage.rs         menus and dialogs to move, rename, archive and delete
  src/nextcloud.rs      preferences, signing in, when to sync
  src/keyring.rs        the app password in the desktop's keyring
  src/editor.rs         the open note: the live editor with its history, search and saving
  src/live/             the live editor: hiding syntax, drawing what stands for it, tables, formulas,
                        keys, clipboard and pictures
  src/update.rs         checking for, downloading and restarting into updates
data/   desktop file, icon, metainfo
install.sh              first install (later ones are done by the app)
scripts/package.sh      builds the release archive
```

The logic that decides file names and what happens to assets is ported from the Android app,
tests included, so both apps treat the shared folder the same way. When one changes, the other
should follow.
