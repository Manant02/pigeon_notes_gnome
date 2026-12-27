//! The colours and order of the pages, kept in a file in the notes folder ([`FILE`]) so that every
//! device shows them alike. The Android app reads and writes the same file; its settings screen and
//! the desktop's page menu change it.
//!
//! ```json
//! { "version": 1, "pages": { "order": ["Pages/Recipes"], "colors": { "Pages/Recipes": "TEAL" }, "rows": 2 } }
//! ```
//!
//! Whatever else is in the file is kept as it is: a newer version of either app may store more.

use crate::library::Page;
use crate::store::Store;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::io;

/// Its name has no dot in front: files that have one are skipped by the sync of the Android app.
pub const FILE: &str = "_pigeon.json";

/// The colour a page is shown in: the same ones, under the same names, as in the Android app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Accent {
    #[default]
    Default,
    Blue,
    Teal,
    Green,
    Lime,
    Amber,
    Orange,
    Red,
    Pink,
    Purple,
}

impl Accent {
    pub const ALL: [Accent; 10] = [
        Accent::Default,
        Accent::Blue,
        Accent::Teal,
        Accent::Green,
        Accent::Lime,
        Accent::Amber,
        Accent::Orange,
        Accent::Red,
        Accent::Pink,
        Accent::Purple,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Accent::Default => "Default",
            Accent::Blue => "Blue",
            Accent::Teal => "Teal",
            Accent::Green => "Green",
            Accent::Lime => "Lime",
            Accent::Amber => "Amber",
            Accent::Orange => "Orange",
            Accent::Red => "Red",
            Accent::Pink => "Pink",
            Accent::Purple => "Purple",
        }
    }

    /// Its name in the file.
    pub fn id(self) -> String {
        self.label().to_uppercase()
    }

    /// The accent called `id`; the default one for a name this version doesn't know.
    pub fn of(id: &str) -> Accent {
        Accent::ALL.into_iter().find(|a| a.id() == id).unwrap_or_default()
    }

    /// Its tones for the light and the dark style. The default follows the desktop's accent colour.
    pub fn tones(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Accent::Default => return None,
            Accent::Blue => ("#0b57d0", "#a8c7fa"),
            Accent::Teal => ("#00696e", "#80d4da"),
            Accent::Green => ("#146c2e", "#9bd79e"),
            Accent::Lime => ("#5b6300", "#c6d26a"),
            Accent::Amber => ("#7d5700", "#efc14c"),
            Accent::Orange => ("#8b4a1f", "#ffb68a"),
            Accent::Red => ("#b3261e", "#f2b8b5"),
            Accent::Pink => ("#8e4457", "#ffb1c4"),
            Accent::Purple => ("#6750a4", "#d0bcff"),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PagePrefs {
    /// Pages in the order chosen for them, by path; the others follow alphabetically.
    pub order: Vec<String>,
    /// Accent names by page path, unknown ones included.
    colors: BTreeMap<String, String>,
    /// Everything in the file, for what this version doesn't know.
    all: Map<String, Value>,
}

impl PagePrefs {
    pub fn parse(text: &str) -> Option<PagePrefs> {
        let Value::Object(all) = serde_json::from_str(text).ok()? else { return None };
        let pages = all.get("pages");
        let order = pages.and_then(|p| p.get("order")).and_then(Value::as_array);
        let colors = pages.and_then(|p| p.get("colors")).and_then(Value::as_object);
        Some(PagePrefs {
            order: order.into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            colors: colors
                .into_iter()
                .flatten()
                .filter_map(|(page, name)| Some((page.clone(), name.as_str()?.to_string())))
                .collect(),
            all,
        })
    }

    pub fn to_text(&self) -> String {
        let mut all = self.all.clone();
        all.entry("version").or_insert(json!(1));
        let pages = all.entry("pages").or_insert(json!({}));
        if !pages.is_object() {
            *pages = json!({});
        }
        pages["order"] = json!(self.order);
        pages["colors"] = json!(self.colors);
        let mut text = serde_json::to_string_pretty(&Value::Object(all)).unwrap_or_default();
        text.push('\n');
        text
    }

    /// What the file in the notes folder says; nothing chosen when there is none or it can't be read.
    pub fn load(store: &Store) -> PagePrefs {
        store.read(FILE).ok().and_then(|t| PagePrefs::parse(&t)).unwrap_or_default()
    }

    /// Changes the file, starting from what is in it now: another device may have changed it since
    /// it was last read. A file that can't be understood is left alone.
    pub fn update(store: &Store, change: impl FnOnce(&mut PagePrefs)) -> io::Result<PagePrefs> {
        let old = match store.read(FILE) {
            Ok(text) => PagePrefs::parse(&text)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("{FILE} can't be understood")))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => PagePrefs::default(),
            Err(e) => return Err(e),
        };
        let mut new = old.clone();
        change(&mut new);
        if new != old {
            store.save(FILE, &new.to_text())?;
        }
        Ok(new)
    }

    pub fn accent(&self, page: &str) -> Accent {
        self.colors.get(page).map(|name| Accent::of(name)).unwrap_or_default()
    }

    pub fn set_accent(&mut self, page: &str, accent: Accent) {
        if accent == Accent::Default {
            self.colors.remove(page);
        } else {
            self.colors.insert(page.to_string(), accent.id());
        }
    }

    /// Puts the pages in the chosen order.
    pub fn sort(&self, pages: &mut [Page]) {
        // Stable: pages without a place stay in alphabetical order after the others.
        pages.sort_by_key(|p| self.order.iter().position(|o| o == p.path()).unwrap_or(usize::MAX));
    }

    /// Moves `page` before `before`, or to the end. `shown`: the paths of all pages as they are
    /// ordered now.
    pub fn place(&mut self, shown: &[String], page: &str, before: Option<&str>) {
        if before == Some(page) {
            return;
        }
        let mut order: Vec<String> = shown.iter().filter(|p| *p != page).cloned().collect();
        let at = before.and_then(|b| order.iter().position(|p| p == b)).unwrap_or(order.len());
        order.insert(at, page.to_string());
        self.order = order;
    }

    /// Keeps the settings of a page that was renamed, or drops those of a deleted one.
    pub fn renamed(&mut self, from: &str, to: Option<&str>) {
        self.order = std::mem::take(&mut self.order)
            .into_iter()
            .filter_map(|p| if p == from { to.map(str::to_string) } else { Some(p) })
            .collect();
        if let Some(color) = self.colors.remove(from)
            && let Some(to) = to
        {
            self.colors.insert(to.to_string(), color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Library;
    use crate::library::tests::TempDir;
    use crate::store::remove_for_good;

    #[test]
    fn colours_and_order_survive_a_round_trip_with_unknown_fields() {
        let text = r#"{"version":3,"theme":"x","pages":{"order":["Pages/B"],"colors":{"Pages/A":"TEAL","Pages/B":"MAUVE"},"rows":3}}"#;
        let mut p = PagePrefs::parse(text).unwrap();
        assert_eq!(p.accent("Pages/A"), Accent::Teal);
        assert_eq!(p.accent("Pages/B"), Accent::Default, "a colour of a newer version");
        p.set_accent("Pages/C", Accent::Red);
        let v: Value = serde_json::from_str(&p.to_text()).unwrap();
        assert_eq!(v["theme"], "x");
        assert_eq!(v["version"], 3);
        assert_eq!(v["pages"]["rows"], 3);
        assert_eq!(v["pages"]["colors"], json!({"Pages/A": "TEAL", "Pages/B": "MAUVE", "Pages/C": "RED"}));
    }

    #[test]
    fn pages_follow_the_chosen_order() {
        let t = TempDir::new();
        for p in ["A", "B", "C", "D"] {
            t.put(&format!("Pages/{p}.md"), "");
        }
        let mut pages = Library::scan(&t.0, None).unwrap().structure().pages;
        let mut prefs = PagePrefs { order: vec!["Pages/C.md".into(), "Pages/gone.md".into()], ..Default::default() };
        let names = |pages: &[Page]| pages.iter().map(|p| p.path()[6..7].to_string()).collect::<String>();
        prefs.sort(&mut pages);
        assert_eq!(names(&pages), "CABD");
        let shown: Vec<String> = pages.iter().map(|p| p.path().to_string()).collect();
        prefs.place(&shown, "Pages/D.md", Some("Pages/A.md"));
        prefs.sort(&mut pages);
        assert_eq!(names(&pages), "CDAB");
        prefs.place(&shown, "Pages/C.md", None);
        prefs.sort(&mut pages);
        assert_eq!(names(&pages), "ABDC");
    }

    #[test]
    fn a_renamed_page_keeps_its_colour_and_place() {
        let mut p = PagePrefs { order: vec!["a".into(), "b".into()], ..Default::default() };
        p.set_accent("a", Accent::Pink);
        p.renamed("a", Some("c"));
        assert_eq!(
            (p.order.clone(), p.accent("c"), p.accent("a")),
            (vec!["c".into(), "b".into()], Accent::Pink, Accent::Default)
        );
        p.renamed("c", None);
        assert_eq!((p.order.clone(), p.accent("c")), (vec!["b".to_string()], Accent::Default));
    }

    #[test]
    fn a_file_that_cannot_be_understood_is_not_overwritten() {
        let t = TempDir::new();
        let store = Store::new(&t.0, remove_for_good);
        PagePrefs::update(&store, |p| p.set_accent("Pages/A", Accent::Blue)).unwrap();
        assert_eq!(PagePrefs::load(&store).accent("Pages/A"), Accent::Blue);
        t.put(FILE, "{ half a file");
        assert!(PagePrefs::update(&store, |p| p.set_accent("Pages/A", Accent::Red)).is_err());
        assert_eq!(t.text(FILE).unwrap(), "{ half a file");
    }
}
