# Pigeon Notes for GNOME

The owner's GNOME desktop app (on their laptop) for the notes the Android app
[Pigeon Notes](https://github.com/manant02/pigeon_notes) manages. [README.md](README.md) describes
the features and the code layout. Read it first.

## Decisions already made (don't revisit without asking)

- **Rust, GTK 4 and libadwaita**, Cargo workspace: `core/` (no GTK, unit-tested) and `app/`.
- The app works on the **local notes folder** that the Nextcloud desktop client syncs; it does not
  sync itself. Syncing with Nextcloud directly (WebDAV, like the Android app) may come later as an
  option.
- It should do **the same as the Android app**. The folder conventions are shared and must stay
  identical: quick notes in the root (`note-yyMMdd-HHmm_Title.md`), `Pages/` (a file or a folder
  of notes, nested folders allowed), `Tags/` (directly there = untagged, `Tags/<Tag>/`), `_archive/`,
  per-note assets in `Name.assets/` (moved or deleted only when no sibling note links into it),
  titles from the first H1, renaming on close (never inside page folders, except a note just
  created there), dot-files and dot-folders skipped. The Rust code in `core/` is a port of the
  Kotlin code (`NoteText`, `NotesRepository`, `BlockParser`, `FolderTree`) with its tests; when
  changing a rule, check the Android app does the same, and suggest the change there too.
- The editor will be the **block-hybrid editor** of the Android app (rendered blocks, one block
  edited as raw Markdown). Until then there is a rendered view and a Markdown source editor.
- The owner's notes are real data. Changes must never lose content: on doubt, keep both versions
  (a `Name (conflict yyyy-MM-dd HH-mm).md` copy). Deleting goes to the desktop's trash.

## Build and test

```bash
cargo test --workspace         # unit tests: run before every commit
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo run -p pigeon-notes      # the app
```

Needs the GTK 4 (≥ 4.14), libadwaita (≥ 1.5) and GtkSourceView 5 development packages (Ubuntu:
`libgtk-4-dev libadwaita-1-dev libgtksourceview-5-dev`).

## In a Claude Code cloud session

- Install the packages above with apt. There is no access to the owner's laptop or Nextcloud.
- The app can be run headless on Xvfb (`Xvfb :7 &`, then `DISPLAY=:7 GDK_BACKEND=x11 cargo run`)
  against a made-up notes folder (point `XDG_CONFIG_HOME` at a settings.json with `notes_dir`, or
  `HOME` at a folder with `Nextcloud/Notes`), driven with `xdotool` and captured with `import
  -window root`. GTK's Broadway backend gives wrong column widths; use Xvfb.
- Flathub is not reachable from the sandbox, so the Flatpak is only built in CI.
- Work on a branch and open a PR. Every push runs the tests in GitHub Actions
  ([.github/workflows/build.yml](.github/workflows/build.yml)) and builds the Flatpak. Merging into
  `main` publishes it as a GitHub Release (`build-<n>`); every push to another branch publishes a
  test build as a pre-release (`test-<branch>`).

## Conventions

- Commit messages: a short subject in the imperative or "Area: change" form, then a body in prose
  explaining what changed and why.
- Doc comments on types and non-obvious functions; comments explain *why*.
