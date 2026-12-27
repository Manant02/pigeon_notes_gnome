//! Copying and pasting. Text goes out as Markdown and as HTML; pictures that come in are stored
//! next to the note, as when they are added on the phone.

use super::LiveView;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib};
use pigeon_core::markdown::BlockKind;
use pigeon_core::{clip, live};
use std::path::{Path, PathBuf};

const MARKDOWN: &str = "text/markdown;charset=utf-8";
const PICTURES: [&str; 5] = ["image/png", "image/jpeg", "image/webp", "image/gif", "image/svg+xml"];

impl LiveView {
    /// Copies the selection. False when nothing is selected.
    pub(super) fn copy(&self) -> bool {
        let (a, b) = self.selection();
        if a == b {
            return false;
        }
        let markdown = self.text()[a..b].to_string();
        let bytes = |s: &str| glib::Bytes::from_owned(s.to_string().into_bytes());
        let provider = gdk::ContentProvider::new_union(&[
            gdk::ContentProvider::for_bytes(MARKDOWN, &bytes(&markdown)),
            gdk::ContentProvider::for_bytes("text/html", &bytes(&clip::to_html(&markdown))),
            gdk::ContentProvider::for_value(&markdown.to_value()),
        ]);
        if self.clipboard().set_content(Some(&provider)).is_err() {
            self.clipboard().set_text(&markdown);
        }
        true
    }

    /// Pastes what is in the clipboard: a picture, files, formatted text or, with `plain`, just text.
    pub(super) fn paste(&self, plain: bool) {
        let view = self.clone();
        glib::spawn_future_local(async move {
            let clipboard = view.clipboard();
            let formats = clipboard.formats();
            let has = |mime: &str| formats.contain_mime_type(mime);
            let has_text =
                formats.contains_type(glib::Type::STRING) || has("text/plain") || has("text/plain;charset=utf-8");
            if !plain && !view.in_code() {
                if has("text/uri-list") || formats.contains_type(gdk::FileList::static_type()) {
                    let files =
                        clipboard.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await;
                    let files = files.ok().and_then(|v| v.get::<gdk::FileList>().ok()).map(|l| l.files());
                    let paths: Vec<PathBuf> = files.into_iter().flatten().filter_map(|f| f.path()).collect();
                    if !paths.is_empty() && paths.iter().all(|p| is_picture(p)) {
                        view.insert_files(&paths);
                        return;
                    }
                }
                // Word processors offer a picture of copied text along with the text.
                if !has_text {
                    if let Some(mime) = PICTURES.iter().find(|m| has(m))
                        && let Some(bytes) = read_bytes(&clipboard, mime).await
                    {
                        view.insert_picture(&bytes, &picture_name(mime));
                        return;
                    }
                    if formats.contains_type(gdk::Texture::static_type())
                        && let Ok(Some(texture)) = clipboard.read_texture_future().await
                    {
                        view.insert_picture(&texture.save_to_png_bytes(), &picture_name("image/png"));
                        return;
                    }
                }
                // Text from a note: the Markdown it came from.
                if has("text/html") && !has(MARKDOWN) {
                    let html = read_bytes(&clipboard, "text/html").await;
                    let html = html.map(|b| decode(&b));
                    if let Some(markdown) = html.and_then(|h| clip::from_html(&h)) {
                        view.insert_text(&markdown);
                        return;
                    }
                }
            }
            if let Ok(Some(text)) = clipboard.read_text_future().await {
                view.insert_text(&text);
            }
        });
    }

    fn in_code(&self) -> bool {
        let at = self.cursor();
        let placed = self.imp().placed.borrow();
        placed.iter().rev().find(|p| p.start <= at).is_some_and(|p| {
            matches!(p.kind, BlockKind::Code | BlockKind::Math | BlockKind::FrontMatter | BlockKind::Html)
        })
    }

    /// Puts text in place of the selection, further lines inside the quote or list it lands in.
    fn insert_text(&self, text: &str) {
        let pasted = text.replace("\r\n", "\n").replace(['\r', '\0'], "");
        let mut before = self.text();
        let mut at = self.selection().0;
        if self.selection().0 != self.selection().1 {
            self.apply(&live::delete_selection(&before, self.selection()));
            before = self.text();
            at = self.cursor();
        }
        let pasted = if pasted.contains('\n') {
            pasted.replace('\n', &format!("\n{}", live::continuation(&before, at)))
        } else {
            pasted
        };
        let end = at + pasted.len();
        self.apply(&live::Edit::replace(at, at, pasted, end));
        self.scroll_mark_onscreen(&self.buffer().get_insert());
    }

    /// Stores a picture with the note and shows it at the cursor.
    fn insert_picture(&self, bytes: &[u8], name: &str) {
        let Some((store, note)) = self.note() else { return };
        match store.insert_asset(&note, bytes, name) {
            Ok(link) => {
                let alt = Path::new(name).file_stem().map(|s| s.to_string_lossy().replace(['[', ']'], ""));
                self.insert_text(&format!("![{}]({link})", alt.unwrap_or_default()));
                // On after the picture, so it shows as one and not as its link.
                let (text, at) = (self.text(), self.cursor());
                let whole_line = super::line_at(&text, at).trim().starts_with("![");
                if whole_line && text[at..].split('\n').next().is_some_and(|rest| rest.trim().is_empty()) {
                    self.apply(&live::enter(&text, (at, at)));
                }
            }
            Err(e) => self.message(&format!("Couldn't add the picture: {e}")),
        }
    }

    fn insert_files(&self, paths: &[PathBuf]) {
        for path in paths {
            match std::fs::read(path) {
                Ok(bytes) => {
                    let name = path.file_name().map_or("image.png".into(), |n| n.to_string_lossy());
                    self.insert_picture(&bytes, &name);
                }
                Err(e) => self.message(&format!("Couldn't read the picture: {e}")),
            }
        }
    }

    pub(super) fn choose_picture(&self) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Pictures"));
        filter.add_mime_type("image/*");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder().title("Add a Picture").filters(&filters).modal(true).build();
        let view = self.clone();
        let window = self.root().and_downcast::<gtk::Window>();
        dialog.open(window.as_ref(), gio::Cancellable::NONE, move |file| {
            if let Some(path) = file.ok().and_then(|f| f.path()) {
                view.insert_files(&[path]);
                view.grab_focus();
            }
        });
    }

    /// Pictures dragged onto the note.
    pub(super) fn setup_drops(&self) {
        let types = [gdk::FileList::static_type(), gdk::Texture::static_type()];
        let drop = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
        drop.set_types(&types);
        drop.set_propagation_phase(gtk::PropagationPhase::Capture);
        let view = self.downgrade();
        drop.connect_drop(move |_, value, x, y| {
            let Some(view) = view.upgrade() else { return false };
            let at = {
                let (bx, by) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
                let mut iter = view.iter_at_location(bx, by);
                let iter = iter.get_or_insert_with(|| view.buffer().end_iter());
                live::rest_place(&view.text(), view.byte_at(iter), false, false)
            };
            if let Ok(files) = value.get::<gdk::FileList>() {
                let paths: Vec<PathBuf> = files.files().iter().filter_map(|f| f.path()).collect();
                if paths.is_empty() || !paths.iter().all(|p| is_picture(p)) {
                    view.message("Only pictures can be added to a note");
                    return false;
                }
                view.select(at, at);
                view.insert_files(&paths);
                return true;
            }
            if let Ok(texture) = value.get::<gdk::Texture>() {
                view.select(at, at);
                view.insert_picture(&texture.save_to_png_bytes(), &picture_name("image/png"));
                return true;
            }
            false
        });
        self.add_controller(drop);
    }
}

fn is_picture(path: &Path) -> bool {
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "avif", "heic", "tif", "tiff"].contains(&extension.as_str())
}

/// A name for a picture that has none: when it was pasted.
fn picture_name(mime: &str) -> String {
    let extension = match mime {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        _ => "png",
    };
    format!("image-{}.{extension}", chrono::Local::now().format("%y%m%d-%H%M%S"))
}

/// Some programs send HTML as UTF-16.
fn decode(bytes: &[u8]) -> String {
    let wide = |b: &[u8], join: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&b.as_chunks().0.iter().map(|c| join(*c)).collect::<Vec<_>>())
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).trim_end_matches('\0').to_string(),
    }
}

async fn read_bytes(clipboard: &gdk::Clipboard, mime: &str) -> Option<Vec<u8>> {
    let (stream, _) = clipboard.read_future(&[mime], glib::Priority::DEFAULT).await.ok()?;
    let mut out = Vec::new();
    loop {
        let part = stream.read_bytes_future(1 << 20, glib::Priority::DEFAULT).await.ok()?;
        if part.is_empty() {
            break;
        }
        out.extend_from_slice(&part);
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_is_read_in_the_encoding_it_comes_in() {
        assert_eq!(decode("<b>ü</b>\0".as_bytes()), "<b>ü</b>");
        assert_eq!(decode(&[0xff, 0xfe, b'h', 0, b'i', 0]), "hi");
        assert!(is_picture(Path::new("/a/B.JPG")));
        assert!(!is_picture(Path::new("/a/b.pdf")));
    }
}
