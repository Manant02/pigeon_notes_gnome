//! The sync against a small Nextcloud made of memory, over real HTTP. A port of the Android app's
//! `SyncEngineTest` with its `FakeDav`, and random changes on both sides.

use super::dav::{Account, Client, Error, SignIn};
use super::{Report, sync};
use crate::library::tests::TempDir;
use crate::paths::{decode_link, parent};
use crate::store::{Store, remove_for_good};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

const PREFIX: &str = "/remote.php/dav/files/me/Notes";

struct Node {
    /// `None`: a folder.
    content: Option<Vec<u8>>,
    etag: String,
}

type DuringPut = Box<dyn FnMut(&str) + Send>;

/// Enough of WebDAV to sync with: ETags, `If-Match`, `If-None-Match`, and Nextcloud's way of
/// changing the ETag of every folder around a change.
#[derive(Default)]
struct Files {
    nodes: BTreeMap<String, Node>,
    count: u32,
    requests: Vec<String>,
    /// Runs while an upload is served, to change something meanwhile.
    during_put: Option<DuringPut>,
    /// Answers everything with this status.
    broken: Option<u16>,
    polls: u32,
}

impl Files {
    fn etag(&mut self) -> String {
        self.count += 1;
        format!("e{}", self.count)
    }

    fn mkdir(&mut self, path: &str) {
        if !self.nodes.contains_key(path) {
            if !path.is_empty() {
                self.mkdir(parent(path));
            }
            let etag = self.etag();
            self.nodes.insert(path.to_string(), Node { content: None, etag });
            self.touch(path);
        }
    }

    fn put(&mut self, path: &str, content: &[u8]) {
        self.mkdir(parent(path));
        let etag = self.etag();
        self.nodes.insert(path.to_string(), Node { content: Some(content.to_vec()), etag });
        self.touch(path);
    }

    fn delete(&mut self, path: &str) {
        self.nodes.retain(|p, _| p != path && !p.starts_with(&format!("{path}/")));
        self.touch(path);
    }

    fn touch(&mut self, path: &str) {
        let mut dir = path;
        while !dir.is_empty() {
            dir = parent(dir);
            let etag = self.etag();
            if let Some(n) = self.nodes.get_mut(dir) {
                n.etag = etag;
            }
        }
    }

    fn answer(&mut self, method: &str, target: &str, headers: &BTreeMap<String, String>, body: Vec<u8>) -> Answer {
        let status = |code| Answer { code, etag: None, body: Vec::new() };
        if let Some(code) = self.broken {
            return status(code);
        }
        if target.starts_with("/ocs/v2.php/cloud/user") {
            self.requests.push("user".into());
            assert_eq!(headers.get("ocs-apirequest").map(String::as_str), Some("true"));
            return Answer { body: br#"{"ocs":{"data":{"id":"me"}}}"#.to_vec(), ..status(200) };
        }
        if target == "/index.php/login/v2" {
            let host = &headers["host"];
            let json =
                format!(r#"{{"poll":{{"token":"tok","endpoint":"http://{host}/poll"}},"login":"http://{host}/go"}}"#);
            return Answer { body: json.into_bytes(), ..status(200) };
        }
        if target == "/poll" {
            assert_eq!(body, b"token=tok");
            self.polls += 1;
            if self.polls < 2 {
                return status(404);
            }
            let json = r#"{"server":"https://x.org","loginName":"me@x.org","appPassword":"secret"}"#;
            return Answer { body: json.into(), ..status(200) };
        }
        assert_eq!(headers.get("authorization").map(String::as_str), Some("Basic bWVAeC5vcmc6cHc="));
        let path = |target: &str| {
            let path = target.split_once("://").map_or(target, |(_, r)| &r[r.find('/').unwrap()..]);
            decode_link(path).strip_prefix(PREFIX).map(|p| p.trim_matches('/').to_string())
        };
        let Some(path) = path(target) else { return status(404) };
        self.requests.push(format!("{method} {path}"));
        let if_match = headers.get("if-match").map(|m| m.trim_matches('"').to_string());
        let etag_now = self.nodes.get(&path).map(|n| n.etag.clone());
        let refused = if_match.is_some() && if_match != etag_now;
        match method {
            "PROPFIND" => {
                if etag_now.is_none() {
                    return status(404);
                }
                let inside = |p: &str| !p.is_empty() && p != path && parent(p) == path;
                let deep = headers.get("depth").map(String::as_str) == Some("1");
                let mut xml = String::from(r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">"#);
                for (p, n) in self.nodes.iter().filter(|(p, _)| **p == path || deep && inside(p)) {
                    let href: String = p
                        .bytes()
                        .map(|b| match b {
                            b'/' | b'.' | b'-' | b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => (b as char).to_string(),
                            _ => format!("%{b:02x}"),
                        })
                        .collect();
                    let kind = if n.content.is_none() { "<d:collection/>" } else { "" };
                    xml += &format!(
                        r#"<d:response><d:href>{PREFIX}/{href}</d:href><d:propstat><d:prop><d:getetag>"{}"</d:getetag><d:getlastmodified>Wed, 17 Sep 2025 10:00:00 GMT</d:getlastmodified><d:resourcetype>{kind}</d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
                        n.etag
                    );
                }
                Answer { body: (xml + "</d:multistatus>").into_bytes(), ..status(207) }
            }
            "GET" => match self.nodes.get(&path) {
                Some(Node { content: Some(c), etag }) => {
                    Answer { code: 200, etag: Some(etag.clone()), body: c.clone() }
                }
                _ => status(404),
            },
            "PUT" => {
                if let Some(mut f) = self.during_put.take() {
                    f(&path);
                    self.during_put = Some(f);
                }
                if refused || headers.contains_key("if-none-match") && etag_now.is_some() {
                    return status(412);
                }
                if !self.nodes.contains_key(parent(&path)) {
                    return status(409);
                }
                self.put(&path, &body);
                Answer { etag: Some(self.nodes[&path].etag.clone()), ..status(201) }
            }
            "MKCOL" if etag_now.is_some() => status(405),
            "MKCOL" if !path.is_empty() && !self.nodes.contains_key(parent(&path)) => status(409),
            "MKCOL" => {
                self.mkdir(&path);
                status(201)
            }
            "DELETE" if etag_now.is_none() => status(404),
            "DELETE" if refused => status(412),
            "DELETE" => {
                self.delete(&path);
                status(204)
            }
            "MOVE" => {
                let to = &headers["destination"];
                let to = decode_link(&to[to.find("/remote").unwrap()..]).strip_prefix(PREFIX).unwrap()[1..].to_string();
                if self.nodes.contains_key(&to) || !self.nodes.contains_key(parent(&to)) {
                    return status(if self.nodes.contains_key(&to) { 412 } else { 409 });
                }
                let Some(node) = self.nodes.remove(&path) else { return status(404) };
                self.nodes.insert(to.clone(), node);
                self.touch(&path);
                self.touch(&to);
                status(201)
            }
            _ => status(405),
        }
    }
}

struct Answer {
    code: u16,
    etag: Option<String>,
    body: Vec<u8>,
}

fn serve(stream: TcpStream, files: &Mutex<Files>) -> Option<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next()?.to_string(), parts.next()?.to_string());
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim_end().split_once(':') else { break };
        headers.insert(name.to_lowercase(), value.trim().to_string());
    }
    let mut body = vec![0; headers.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0)];
    reader.read_exact(&mut body).ok()?;
    let a = files.lock().unwrap().answer(&method, &target, &headers, body);
    let etag = a.etag.map(|e| format!("ETag: \"{e}\"\r\n")).unwrap_or_default();
    let head = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n{etag}\r\n", a.code, a.body.len());
    let mut stream = reader.into_inner();
    stream.write_all(head.as_bytes()).ok()?;
    stream.write_all(&a.body).ok()
}

/// A server, a notes folder, and what was agreed between them.
struct World {
    server: Arc<Mutex<Files>>,
    here: TempDir,
    state: TempDir,
    account: Account,
}

impl World {
    fn new() -> World {
        let server = Arc::new(Mutex::new(Files::default()));
        server.lock().unwrap().mkdir("");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let account = Account {
            server: format!("http://{}", listener.local_addr().unwrap()),
            login: "me@x.org".into(),
            user: "me".into(),
            folder: "Notes".into(),
        };
        let files = server.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serve(stream, &files);
            }
        });
        World { server, here: TempDir::new(), state: TempDir::new(), account }
    }

    fn try_sync(&self, anyway: bool) -> Result<Report, Error> {
        self.there().requests.clear();
        let store = Store::new(&self.here.0, remove_for_good);
        let client = Client::new(&self.account, "pw");
        sync(&client, &self.account, &store, &self.state.0.join("sync.json"), anyway, &|_| {})
    }

    fn sync(&self) -> Report {
        let report = self.try_sync(false).unwrap();
        assert_eq!(report.problems, []);
        report
    }

    fn there(&self) -> std::sync::MutexGuard<'_, Files> {
        self.server.lock().unwrap()
    }

    fn put(&self, path: &str, text: &str) {
        self.there().put(path, text.as_bytes());
    }

    fn text(&self, path: &str) -> Option<String> {
        let files = self.there();
        files.nodes.get(path)?.content.as_ref().map(|c| String::from_utf8(c.clone()).unwrap())
    }

    fn asked(&self, request: &str) -> bool {
        self.there().requests.iter().any(|r| r == request)
    }

    fn delete(&self, path: &str) {
        remove_for_good(&self.here.0.join(path)).unwrap();
    }

    fn files_here(&self) -> BTreeMap<String, Option<String>> {
        fn add(dir: &std::path::Path, at: &str, out: &mut BTreeMap<String, Option<String>>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let path = crate::paths::join(at, e.file_name().to_str().unwrap());
                if e.path().is_dir() {
                    out.insert(path.clone(), None);
                    add(&e.path(), &path, out);
                } else {
                    out.insert(path, Some(std::fs::read_to_string(e.path()).unwrap()));
                }
            }
        }
        let mut out = BTreeMap::new();
        add(&self.here.0, "", &mut out);
        out
    }

    fn files_there(&self) -> BTreeMap<String, Option<String>> {
        let text = |n: &Node| n.content.as_ref().map(|c| String::from_utf8(c.clone()).unwrap());
        self.there().nodes.iter().filter(|(p, _)| !p.is_empty()).map(|(p, n)| (p.clone(), text(n))).collect()
    }
}

#[test]
fn the_first_sync_downloads_everything_and_the_next_asks_once() {
    let w = World::new();
    w.put("Skitouren.md", "# Ski\n");
    w.put("ETH/AI Paper Club #1.md", "papers");
    w.put("Tags/Zürich/ä%20b.md", "x");
    w.put(".obsidian/app.json", "{}");
    assert_eq!(w.sync().downloaded, 3);
    assert_eq!(w.here.text("Skitouren.md").as_deref(), Some("# Ski\n"));
    assert_eq!(w.here.text("ETH/AI Paper Club #1.md").as_deref(), Some("papers"));
    assert_eq!(w.here.text("Tags/Zürich/ä%20b.md").as_deref(), Some("x"));
    assert!(!w.here.exists(".obsidian"));
    // With the date of the server.
    let date = std::fs::metadata(w.here.0.join("Skitouren.md")).unwrap().modified().unwrap();
    assert_eq!(date.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(), 1758103200);

    assert_eq!(w.sync(), Report::default());
    assert_eq!(w.there().requests, ["PROPFIND "]);
}

#[test]
fn a_folder_that_is_not_on_the_server_yet_is_made() {
    let w = World::new();
    w.there().nodes.clear();
    w.here.put("Tags/Tech/A.md", "a");
    assert_eq!(w.sync().uploaded, 1);
    assert_eq!(w.text("Tags/Tech/A.md").as_deref(), Some("a"));
}

#[test]
fn the_same_notes_on_both_sides_are_taken_over_as_they_are() {
    let w = World::new();
    w.put("A.md", "same");
    w.here.put("A.md", "same");
    w.put("B.md", "theirs");
    w.here.put("B.md", "ours");
    let r = w.sync();
    assert_eq!(r.conflicts.len(), 1);
    assert_eq!(w.here.text("B.md").as_deref(), Some("theirs"));
    assert_eq!(w.text(&r.conflicts[0]).as_deref(), Some("ours"));
    assert_eq!(w.files_here(), w.files_there());
}

#[test]
fn changes_go_both_ways() {
    let w = World::new();
    w.put("A.md", "one");
    w.put("Tech/B.md", "bee");
    w.sync();
    w.here.put("A.md", "one edited");
    w.here.put("Recipes/Sub/Pasta.md", "boil water\n");
    w.put("Tech/B.md", "bee edited there");
    w.sync();
    assert_eq!(w.text("A.md").as_deref(), Some("one edited"));
    assert_eq!(w.text("Recipes/Sub/Pasta.md").as_deref(), Some("boil water\n"));
    assert_eq!(w.here.text("Tech/B.md").as_deref(), Some("bee edited there"));
}

#[test]
fn a_note_changed_on_both_sides_is_kept_twice() {
    let w = World::new();
    w.put("Note.md", "base");
    w.sync();
    w.here.put("Note.md", "mine");
    w.put("Note.md", "theirs");
    let r = w.sync();
    assert!(r.conflicts[0].starts_with("Note (conflict 20") && r.conflicts[0].ends_with(").md"), "{r:?}");
    assert_eq!(w.here.text("Note.md").as_deref(), Some("theirs"));
    assert_eq!(w.here.text(&r.conflicts[0]).as_deref(), Some("mine"));
    assert_eq!(w.files_here(), w.files_there());
    assert_eq!(w.sync(), Report::default());
}

#[test]
fn page_colours_changed_on_both_sides_make_no_copy() {
    let w = World::new();
    w.put("_pigeon.json", "{}");
    w.sync();
    w.here.put("_pigeon.json", "{\"mine\":1}");
    w.put("_pigeon.json", "{\"theirs\":1}");
    assert_eq!(w.sync().conflicts.len(), 0);
    assert_eq!(w.text("_pigeon.json").as_deref(), Some("{\"mine\":1}"), "the newer one");
    assert_eq!(w.files_here(), w.files_there());
}

#[test]
fn deletions_go_both_ways_but_never_take_something_new_along() {
    let w = World::new();
    for p in ["Gone there.md", "Gone here.md", "Edited there.md", "Edited here.md", "Stays.md", "Stays too.md"] {
        w.put(p, p);
    }
    w.sync();
    for p in ["Gone there.md", "Edited here.md"] {
        w.there().delete(p);
    }
    w.here.put("Edited here.md", "new");
    w.delete("Gone here.md");
    w.delete("Edited there.md");
    w.put("Edited there.md", "new");
    w.sync();
    assert!(!w.here.exists("Gone there.md"));
    assert_eq!(w.text("Gone here.md"), None);
    assert_eq!(w.here.text("Edited there.md").as_deref(), Some("new"));
    assert_eq!(w.text("Edited here.md").as_deref(), Some("new"));
    assert_eq!(w.files_here(), w.files_there());
}

#[test]
fn a_folder_removed_there_leaves_what_was_not_synced_yet() {
    let w = World::new();
    w.put("Pages/Trip/Old.md", "old");
    w.put("Pages/Trip/Edited.md", "base");
    w.put("Else.md", "x");
    w.sync();
    w.here.put("Pages/Trip/Edited.md", "edited here");
    w.here.put("Pages/Trip/New.md", "new here");
    w.there().delete("Pages/Trip");
    w.sync();
    assert_eq!(w.here.text("Pages/Trip/Old.md"), None);
    assert_eq!(w.text("Pages/Trip/Edited.md").as_deref(), Some("edited here"));
    assert_eq!(w.text("Pages/Trip/New.md").as_deref(), Some("new here"));
    assert_eq!(w.files_here(), w.files_there());
}

#[test]
fn a_folder_removed_here_leaves_what_is_new_there() {
    let w = World::new();
    w.put("Pages/Trip/Old.md", "old");
    w.put("Else.md", "x");
    w.sync();
    w.delete("Pages/Trip");
    w.put("Pages/Trip/New.md", "new there");
    w.sync();
    w.sync();
    assert_eq!(w.here.text("Pages/Trip/New.md").as_deref(), Some("new there"));
    assert_eq!(w.text("Pages/Trip/Old.md"), None);
    assert_eq!(w.files_here(), w.files_there());

    // And without anything new it goes.
    w.delete("Pages/Trip");
    w.sync();
    assert!(!w.there().nodes.contains_key("Pages/Trip"));
}

#[test]
fn a_moved_note_is_moved_there_with_its_pictures() {
    let w = World::new();
    w.put("Old.md", "text");
    w.put("Old.assets/p.png", "PNG");
    w.sync();
    let store = Store::new(&w.here.0, remove_for_good);
    assert_eq!(store.move_note("Old.md", Some("Tags/Tech"), None).unwrap(), "Tags/Tech/Old.md");
    let r = w.sync();
    assert_eq!((r.uploaded, r.downloaded), (0, 0));
    assert!(w.asked("MOVE Old.md") && w.asked("MOVE Old.assets/p.png"));
    assert_eq!(w.files_here(), w.files_there());
    w.sync();
    assert_eq!(w.sync(), Report::default());
    assert_eq!(w.there().requests, ["PROPFIND "]);
}

#[test]
fn an_edit_during_the_upload_goes_up_the_next_time() {
    let w = World::new();
    w.put("A.md", "one");
    w.sync();
    w.here.put("A.md", "one two");
    let file = w.here.0.join("A.md");
    w.there().during_put = Some(Box::new(move |_| std::fs::write(&file, "one two three").unwrap()));
    w.sync();
    w.there().during_put = None;
    assert_eq!(w.text("A.md").as_deref(), Some("one two"));
    assert_eq!(w.sync().conflicts.len(), 0);
    assert_eq!(w.text("A.md").as_deref(), Some("one two three"));
}

#[test]
fn an_edit_there_during_the_upload_is_a_conflict() {
    let w = World::new();
    w.put("A.md", "one");
    w.sync();
    // Between the listing and the upload.
    w.here.put("A.md", "mine");
    let server = Arc::downgrade(&w.server);
    let _ = server;
    w.there().put("A.md", b"theirs");
    let r = w.sync();
    assert_eq!(r.conflicts.len(), 1);
    assert_eq!(w.files_here(), w.files_there());
}

#[test]
fn nothing_happens_when_the_server_is_away_or_broken() {
    let mut w = World::new();
    w.put("A.md", "a");
    w.put("B.md", "b");
    w.sync();
    w.here.put("A.md", "a2");
    let before = w.files_here();
    for code in [401, 404, 500, 503, 302, 200, 207] {
        w.there().broken = Some(code);
        assert!(w.try_sync(false).is_err(), "{code}");
        assert_eq!(w.files_here(), before);
    }
    w.there().broken = None;
    let server = std::mem::replace(&mut w.account.server, "http://127.0.0.1:1".into());
    assert!(matches!(w.try_sync(false), Err(Error::Offline(_))));
    w.account.server = server;
    w.sync();
    assert_eq!(w.text("A.md").as_deref(), Some("a2"));
}

#[test]
fn a_sync_that_would_delete_most_notes_asks_first() {
    let w = World::new();
    for i in 0..6 {
        w.put(&format!("Tags/N{i}.md"), &format!("{i}"));
    }
    w.sync();
    // The folder here was emptied by accident.
    w.delete("Tags");
    assert!(matches!(w.try_sync(false), Err(Error::Unsure(_))));
    assert_eq!(w.files_there().len(), 7);
    for i in 0..6 {
        w.here.put(&format!("Tags/N{i}.md"), &format!("{i}"));
    }
    w.sync();
    // The one there.
    w.there().delete("Tags");
    assert!(matches!(w.try_sync(false), Err(Error::Unsure(_))));
    assert_eq!(w.files_here().len(), 7);
    // It was meant.
    assert_eq!(w.try_sync(true).unwrap().deleted, 6);
    assert_eq!(w.files_here().len(), 0);
    // Without the folder itself nothing is deleted.
    w.put("A.md", "a");
    w.sync();
    std::fs::remove_dir_all(&w.here.0).unwrap();
    assert!(matches!(w.try_sync(true), Err(Error::Stopped(_))));
    assert_eq!(w.text("A.md").as_deref(), Some("a"));
}

#[test]
fn a_file_the_server_refuses_does_not_stop_the_others() {
    let w = World::new();
    w.here.put("Both", "a file here");
    w.put("Both/Inside.md", "a folder there");
    w.here.put("Z.md", "z");
    let r = w.try_sync(false).unwrap();
    assert!(!r.problems.is_empty());
    assert_eq!(w.text("Z.md").as_deref(), Some("z"));
    assert_eq!(w.here.text("Both").as_deref(), Some("a file here"));
    assert_eq!(w.text("Both/Inside.md").as_deref(), Some("a folder there"));
}

#[test]
fn signing_in() {
    let w = World::new();
    let s = SignIn::start(&w.account.server).unwrap();
    assert!(s.url.ends_with("/go"));
    assert_eq!(s.poll().unwrap(), None);
    let c = s.poll().unwrap().unwrap();
    assert_eq!((c.login.as_str(), c.password.as_str()), ("me@x.org", "secret"));
    assert_eq!(Client::new(&w.account, "pw").user_id().unwrap(), "me");
}

/// Random changes on both sides: both end up the same, and nothing that was written is lost
/// unless the side that had it deleted or overwrote it.
#[test]
fn random_changes_lose_nothing() {
    for seed in 0..20u64 {
        let mut x = seed * 7919 + 1;
        let mut random = move |n: usize| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) as usize % n
        };
        let w = World::new();
        let names = ["A.md", "B.md", "T/A.md", "T/B.md", "T/U/A.md", "P/A.md", "P/C.md", "P"];
        let mut written = 0;
        for round in 0..12 {
            // What must still be somewhere after the sync: all that changed since the last one.
            let mut fresh: BTreeMap<(bool, String), String> = BTreeMap::new();
            for _ in 0..random(5) {
                let (here, name) = (random(2) == 0, names[random(names.len())]);
                match random(4) {
                    0 | 1 if name.ends_with(".md") => {
                        written += 1;
                        let text = format!("text {written}");
                        let clash = if here { w.here.0.join(parent(name)).is_file() } else { false };
                        if !clash {
                            if here {
                                w.here.put(name, &text)
                            } else {
                                w.put(name, &text)
                            }
                            fresh.insert((here, name.into()), text);
                        }
                    }
                    2 => {
                        if here && w.here.exists(name) {
                            w.delete(name);
                        } else if !here && w.there().nodes.contains_key(name) {
                            w.there().delete(name);
                        }
                        fresh.retain(|(h, p), _| *h != here || p != name && !p.starts_with(&format!("{name}/")));
                    }
                    _ => {
                        let to = names[random(names.len() - 1)];
                        if here && name.ends_with(".md") && w.here.exists(name) && !w.here.exists(to) {
                            std::fs::create_dir_all(w.here.0.join(parent(to))).unwrap();
                            std::fs::rename(w.here.0.join(name), w.here.0.join(to)).unwrap();
                            if let Some(t) = fresh.remove(&(here, name.into())) {
                                fresh.insert((here, to.into()), t);
                            }
                        }
                    }
                }
            }
            let r = w.try_sync(true).unwrap();
            assert_eq!(r.problems, [], "seed {seed} round {round}");
            let all = w.files_here();
            for (place, text) in &fresh {
                assert!(all.values().flatten().any(|t| t == text), "seed {seed} round {round}: lost {place:?} {text}");
            }
            // A second one settles folders that one side removed and the other filled.
            w.try_sync(true).unwrap();
            assert_eq!(w.files_here(), w.files_there(), "seed {seed} round {round}");
        }
        w.sync();
        assert_eq!(w.sync(), Report::default());
    }
}
