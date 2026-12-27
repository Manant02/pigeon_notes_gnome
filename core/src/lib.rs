//! The logic of Pigeon Notes that needs neither GTK nor a running app, so it can be unit-tested:
//! the folder conventions shared with the Android app, note titles and file names, the Markdown
//! block parser and the operations that create, rename, move and delete notes on disk.
//!
//! Paths are always relative to the notes folder and use `/`, like on the server (`Pages/Recipes/Pasta.md`).

pub mod clip;
pub mod commands;
pub mod editor;
pub mod folder_tree;
pub mod history;
pub mod library;
pub mod live;
pub mod markdown;
pub mod note_text;
pub mod page_prefs;
pub mod paths;
pub mod store;
pub mod sync;
pub mod update;
