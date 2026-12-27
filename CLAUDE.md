# Pigeon Notes for GNOME

The owner's GNOME desktop app (on their laptop) for the notes the Android app
[Pigeon Notes](https://github.com/manant02/pigeon_notes) manages. [README.md](README.md) describes
the features and the code layout. Read it first.

## Decisions already made (don't revisit without asking)

- **Rust, GTK 4 and libadwaita**, Cargo workspace: `core/` (no GTK, unit-tested) and `app/`.
- The app works on the **local notes folder**. Usually the Nextcloud desktop client syncs it; where
  there is none, the app can sync it itself (`core/src/sync`, off until the user signs in, refused
  for a folder the client syncs).
- The colours and order of the pages are in `_pigeon.json` in the notes folder, shared with the
  Android app (`PagePrefs`): keep the format the same in both and keep fields that are not known.
- It should do **the same as the Android app**. The folder conventions are shared and must stay
  identical: quick notes in the root (`note-yyMMdd-HHmm_Title.md`), `Pages/` (a file or a folder
  of notes, nested folders allowed), `Tags/` (directly there = untagged, `Tags/<Tag>/`), `_archive/`,
  per-note assets in `Name.assets/` (moved or deleted only when no sibling note links into it),
  titles from the first H1, renaming on close (never inside page folders, except a note just
  created there), dot-files and dot-folders skipped. The Rust code in `core/` is a port of the
  Kotlin code (`NoteText`, `NotesRepository`, `BlockParser`, `FolderTree`) with its tests; when
  changing a rule, check the Android app does the same, and suggest the change there too.
- The editor works **like Typora** (the owner's choice): the whole note is always editable, the
  Markdown syntax is hidden and shows only at the cursor, and nothing ever turns into a block of
  source. The buffer holds the note's Markdown as it is on disk; tags hide and style it
  (`app/src/live/`). There is also a plain Markdown view (Ctrl+E). How blocks split and join is
  decided by `core/src/editor.rs`, a port of the Android `DocumentModel`/`EnterKey` with their tests
  (and the random editing sessions of `EditorFuzzTest`); what follows from the hidden syntax is in
  `core/src/live.rs`. Keep both apps' editing rules the same, and add tests when changing them.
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
- GTK aborts when the pointer is below the text of a line that has hidden text, so the live editor
  never leaves room below a line but above the next one (`Placed` in `app/src/live/`).
- Testing an update: `PIGEON_BUILD=<n> scripts/package.sh` makes archives with any build number;
  serve them and a releases JSON with `python3 -m http.server`, point `PIGEON_RELEASES_URL` (app
  and install.sh) at it, and set `HOME` so the app runs from `$HOME/.local/bin`. Set `NO_PROXY`
  for 127.0.0.1 in the cloud sandbox.

## Releases and updates

- **Commit straight to `main` and push; no branches, no pull requests** (the owner's choice: they
  don't want to merge by hand). So run the tests, Clippy and rustfmt before every push, and try
  the change in the running app when it touches the UI.
- Every push to `main` builds the app in an `ubuntu:26.04` container (the owner's laptop runs
  Ubuntu 26.04) and publishes a release `build-<n>`, n = `git rev-list --count HEAD`, with the
  archive `pigeon-notes-0.1.<n>-x86_64.tar.gz`. The installed app updates itself from those
  releases within three hours or on its next start, so a push reaches the owner without anything
  else to do. Never rewrite `main`'s history: the build number must only grow.
- The updater relies on the release tags (`build-<n>`), the archive name and layout
  (`pigeon-notes/bin`, `pigeon-notes/share`), GitHub's asset digests and the repo being public.
  Keep these when changing `build.yml` or `scripts/package.sh`.

## Conventions

- Commit messages: a short subject in the imperative or "Area: change" form, then a body in prose
  explaining what changed and why.
- Doc comments on types and non-obvious functions; comments explain *why*.
