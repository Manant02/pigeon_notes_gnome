//! A small WebDAV client for the notes folder of one Nextcloud account, and the sign-in that gives
//! this computer an app password of its own. A port of the Android app's `WebDavClient`, `DavXml`
//! and `LoginFlowV2`.

use crate::paths::decode_link;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;
use ureq::http;

const AGENT: &str = "PigeonNotes/0.1 (GNOME)";
const DAV: &str = "DAV:";

/// Where to sync to, and as whom. The app password is not part of it: that is in the keyring.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    /// `https://cloud.example.org`
    pub server: String,
    /// What the user signs in with, possibly an email address.
    pub login: String,
    /// The user's id on the server, which names their files folder there.
    pub user: String,
    /// The notes folder on the server, such as `Notes`.
    pub folder: String,
}

#[derive(Debug)]
pub enum Error {
    /// The server answered with an error.
    Http { code: u16, message: String },
    /// The server can't be reached.
    Offline(String),
    /// A file here can't be read or written.
    Io(std::io::Error),
    /// The sync can't go on.
    Stopped(String),
    /// It stopped itself, as it would delete most of the notes. The user may know better.
    Unsure(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Http { code: 401, .. } => write!(f, "The server doesn't accept the sign-in any more"),
            Error::Http { code: 404, message } => write!(f, "Not found on the server ({message})"),
            Error::Http { code: 507, .. } => write!(f, "There is no space left on the server"),
            Error::Http { code, message } => write!(f, "The server answered {code}: {message}"),
            Error::Offline(m) => write!(f, "The server can't be reached: {m}"),
            Error::Io(e) => write!(f, "{e}"),
            Error::Stopped(m) | Error::Unsure(m) => write!(f, "{m}"),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::Io(e)
    }
}

impl Error {
    pub fn code(&self) -> u16 {
        if let Error::Http { code, .. } = self { *code } else { 0 }
    }
}

fn offline(e: ureq::Error) -> Error {
    Error::Offline(e.to_string())
}

pub type Result<T> = std::result::Result<T, Error>;

/// One file or folder on the server. `path` is relative to the notes folder; `""` is that itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub is_dir: bool,
    pub etag: Option<String>,
    /// Seconds since 1970; 0 when the server doesn't say.
    pub modified: i64,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(40)))
        .timeout_global(Some(Duration::from_secs(300)))
        .user_agent(AGENT)
        // Every status is an answer to look at, and a redirect would lose the method.
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .allow_non_standard_methods(true)
        .build()
        .into()
}

fn basic_auth(user: &str, password: &str) -> String {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::from("Basic ");
    for c in format!("{user}:{password}").as_bytes().chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { CHARS[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

/// Everything but what is certainly safe in a path is escaped.
fn encode(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// ETags are compared as they are, without the quotes and the mark of a weak one: the server
/// writes them differently in headers and listings.
fn plain_etag(raw: &str) -> String {
    let raw = raw.trim();
    raw.strip_prefix("W/").unwrap_or(raw).trim_matches('"').to_string()
}

pub struct Client {
    account: Account,
    password: String,
    agent: ureq::Agent,
    auth: String,
    server: String,
    /// The address of the notes folder, without a slash at the end.
    root: String,
    /// The path part of it, not escaped: what the server's listings start with.
    root_path: String,
}

type Answer = http::Response<ureq::Body>;

impl Client {
    pub fn new(account: &Account, password: &str) -> Client {
        let server = account.server.trim_end_matches('/').to_string();
        let path = format!("/remote.php/dav/files/{}/{}", account.user, account.folder.trim_matches('/'));
        let path = path.trim_end_matches('/').to_string();
        // The server may be in a folder of its host: `https://example.org/cloud`.
        let base = server.split_once("://").and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..])).unwrap_or("");
        Client {
            account: account.clone(),
            password: password.to_string(),
            agent: agent(),
            auth: basic_auth(&account.login, password),
            root: format!("{server}{}", encode(&path)),
            root_path: format!("{}{path}", decode_link(base)),
            server,
        }
    }

    /// The same account in another folder.
    pub(super) fn at(&self, folder: &str) -> Client {
        Client::new(&Account { folder: folder.to_string(), ..self.account.clone() }, &self.password)
    }

    fn url(&self, path: &str, is_dir: bool) -> String {
        let slash = if is_dir { "/" } else { "" };
        if path.is_empty() { format!("{}{slash}", self.root) } else { format!("{}/{}{slash}", self.root, encode(path)) }
    }

    fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Answer> {
        let mut request = http::Request::builder().method(method).uri(url).header("Authorization", &self.auth);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let bad = |e: http::Error| Error::Http { code: 0, message: e.to_string() };
        match body {
            Some(b) => self.agent.run(request.body(b).map_err(bad)?),
            None => self.agent.run(request.body(()).map_err(bad)?),
        }
        .map_err(offline)
    }

    /// The user's id on the server, which the address of their files needs. It isn't the login
    /// name when they sign in with an email address.
    pub fn user_id(&self) -> Result<String> {
        let url = format!("{}/ocs/v2.php/cloud/user?format=json", self.server);
        let answer = self.send("GET", &url, &[("OCS-APIRequest", "true")], None)?;
        let text = body(expect(answer, "user", |c| c == 200)?)?;
        let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        match json["ocs"]["data"]["id"].as_str() {
            Some(id) if !id.is_empty() => Ok(id.to_string()),
            _ => Err(Error::Http { code: 200, message: "no user id in the answer".into() }),
        }
    }

    /// Has the server forget the app password this client uses.
    pub fn drop_password(&self) -> Result<()> {
        let url = format!("{}/ocs/v2.php/core/apppassword", self.server);
        expect(self.send("DELETE", &url, &[("OCS-APIRequest", "true")], None)?, "sign-out", |c| c == 200).map(|_| ())
    }

    /// What is in a folder, with the folder itself; with `deep` off only the file or folder itself.
    pub fn list(&self, path: &str, deep: bool) -> Result<Vec<Entry>> {
        const BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:getetag/><d:getlastmodified/><d:resourcetype/></d:prop></d:propfind>"#;
        let headers = [("Depth", if deep { "1" } else { "0" }), ("Content-Type", "application/xml; charset=utf-8")];
        let answer = self.send("PROPFIND", &self.url(path, deep), &headers, Some(BODY.as_bytes()))?;
        let entries = parse_listing(&body(expect(answer, path, |c| c == 207)?)?, &self.root_path)?;
        // A listing without the folder itself is some other page, not an empty folder.
        if !entries.iter().any(|e| e.path == path) {
            return Err(Error::Http { code: 207, message: format!("the listing of “{path}” makes no sense") });
        }
        Ok(entries)
    }

    pub fn etag(&self, path: &str) -> Result<Option<String>> {
        Ok(self.list(path, false)?.into_iter().next().and_then(|e| e.etag))
    }

    /// A file's content and ETag.
    pub fn download(&self, path: &str) -> Result<(Vec<u8>, Option<String>)> {
        let mut answer = expect(self.send("GET", &self.url(path, false), &[], None)?, path, |c| c == 200)?;
        let etag = etag_of(&answer);
        let bytes = answer.body_mut().with_config().limit(2 << 30).read_to_vec().map_err(offline)?;
        Ok((bytes, etag))
    }

    /// Uploads a file and returns its new ETag. With `if_match` the server refuses (412) if its
    /// copy changed; with `if_none_match` if there is anything already.
    pub fn upload(
        &self,
        path: &str,
        bytes: &[u8],
        modified: i64,
        if_match: Option<&str>,
        if_none_match: bool,
    ) -> Result<Option<String>> {
        let (modified, tag) = (modified.to_string(), if_match.map(|m| format!("\"{m}\"")));
        let mut headers = vec![("X-OC-Mtime", modified.as_str()), ("Content-Type", content_type(path))];
        headers.extend(tag.as_deref().map(|t| ("If-Match", t)));
        if if_none_match {
            headers.push(("If-None-Match", "*"));
        }
        let answer = self.send("PUT", &self.url(path, false), &headers, Some(bytes))?;
        Ok(etag_of(&expect(answer, path, |c| matches!(c, 200 | 201 | 204))?))
    }

    /// Creates a folder; it is no error if there is one.
    pub fn make_dir(&self, path: &str) -> Result<()> {
        let answer = self.send("MKCOL", &self.url(path, true), &[], None)?;
        expect(answer, path, |c| matches!(c, 200 | 201 | 405)).map(|_| ())
    }

    pub fn move_file(&self, from: &str, to: &str) -> Result<()> {
        let to = self.url(to, false);
        let headers = [("Destination", to.as_str()), ("Overwrite", "F")];
        let answer = self.send("MOVE", &self.url(from, false), &headers, None)?;
        expect(answer, from, |c| matches!(c, 200 | 201 | 204)).map(|_| ())
    }

    /// Deletes a file or folder; it is no error if it is gone.
    pub fn delete(&self, path: &str, is_dir: bool, if_match: Option<&str>) -> Result<()> {
        let tag = if_match.map(|m| format!("\"{m}\""));
        let headers: Vec<_> = tag.as_deref().map(|t| ("If-Match", t)).into_iter().collect();
        let answer = self.send("DELETE", &self.url(path, is_dir), &headers, None)?;
        expect(answer, path, |c| matches!(c, 200 | 204 | 404)).map(|_| ())
    }
}

fn expect(mut answer: Answer, what: &str, ok: impl Fn(u16) -> bool) -> Result<Answer> {
    let code = answer.status().as_u16();
    if ok(code) {
        return Ok(answer);
    }
    // Nextcloud explains itself in `<s:message>`.
    let text = answer.body_mut().read_to_string().unwrap_or_default();
    let said = text.split_once("<s:message>").and_then(|(_, t)| t.split_once("</s:message>")).map(|(m, _)| m.trim());
    let message = said.filter(|m| !m.is_empty()).map_or(what.to_string(), |m| format!("{what}: {m}"));
    Err(Error::Http { code, message })
}

fn body(mut answer: Answer) -> Result<String> {
    answer.body_mut().with_config().limit(200 << 20).read_to_string().map_err(offline)
}

fn etag_of(answer: &Answer) -> Option<String> {
    let header = |name| answer.headers().get(name).and_then(|v| v.to_str().ok());
    header("OC-ETag").or(header("ETag")).map(plain_etag).filter(|e| !e.is_empty())
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "md" => "text/markdown; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// The entries of a `multistatus` answer below `root`. A broken answer is an error, never an empty
/// folder: that would delete the notes here.
fn parse_listing(xml: &str, root: &str) -> Result<Vec<Entry>> {
    let bad = |m: String| Error::Http { code: 207, message: format!("unreadable listing: {m}") };
    let doc = roxmltree::Document::parse(xml.trim_start()).map_err(|e| bad(e.to_string()))?;
    let named = |n: &roxmltree::Node, name: &str| n.has_tag_name((DAV, name));
    let mut out = Vec::new();
    for response in doc.descendants().filter(|n| named(n, "response")) {
        let text = |parent: roxmltree::Node, name: &str| {
            parent.children().find(|n| named(n, name)).and_then(|n| n.text()).map(str::to_string)
        };
        let href = text(response, "href").ok_or_else(|| bad("an entry without an address".into()))?;
        // An address may be whole or only a path.
        let path = match href.split_once("://") {
            Some((_, rest)) => rest.find('/').map_or("", |i| &rest[i..]),
            None => href.as_str(),
        };
        let path = decode_link(path);
        let Some(rest) = path.trim_end_matches('/').strip_prefix(root) else { continue };
        if !rest.is_empty() && !rest.starts_with('/') {
            continue; // `Notes2` isn't in `Notes`
        }
        let rest = rest.trim_start_matches('/');
        // Never outside the notes folder, whatever the server says.
        if rest.split('/').any(|s| s == ".." || s == "." || s.is_empty()) && !rest.is_empty() || rest.contains('\0') {
            continue;
        }
        // Only the part with status 200 has real values.
        let prop = response
            .children()
            .filter(|n| named(n, "propstat"))
            .find(|n| text(*n, "status").is_some_and(|s| s.contains(" 200")))
            .and_then(|n| n.children().find(|c| named(c, "prop")));
        let prop = prop.ok_or_else(|| bad(format!("nothing about “{rest}”")))?;
        out.push(Entry {
            path: rest.to_string(),
            is_dir: prop.descendants().any(|n| named(&n, "collection")),
            etag: text(prop, "getetag").map(|e| plain_etag(&e)),
            modified: text(prop, "getlastmodified").map_or(0, |d| http_date(&d)),
        });
    }
    Ok(out)
}

/// Seconds since 1970. The name of the weekday isn't looked at.
fn http_date(s: &str) -> i64 {
    let s = s.split_once(", ").map_or(s, |(_, rest)| rest).trim();
    chrono::NaiveDateTime::parse_from_str(s, "%d %b %Y %H:%M:%S GMT").map_or(0, |d| d.and_utc().timestamp())
}

/// Nextcloud's "Login Flow v2": the user signs in in the browser, and the server hands this
/// computer a password of its own. The real password never comes by here.
pub struct SignIn {
    server: String,
    /// The page to open in the browser.
    pub url: String,
    endpoint: String,
    token: String,
}

/// What a sign-in gives: server, login name and app password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub server: String,
    pub login: String,
    pub password: String,
}

/// The address as typed, with `https://` when nothing is said about it.
pub fn server_address(typed: &str) -> String {
    let typed = typed.trim().trim_end_matches('/');
    let typed = typed.strip_suffix("/index.php").unwrap_or(typed);
    if typed.contains("://") { typed.to_string() } else { format!("https://{typed}") }
}

/// A server behind a proxy may think its address begins with `http://`. The password must not go
/// over the net in the clear when the address the user typed does not.
fn as_safe_as(typed: &str, given: String) -> String {
    match given.strip_prefix("http://") {
        Some(rest) if typed.starts_with("https://") => format!("https://{rest}"),
        _ => given,
    }
}

impl SignIn {
    pub fn start(server: &str) -> Result<SignIn> {
        let answer = agent().post(format!("{server}/index.php/login/v2")).send_empty().map_err(offline)?;
        let text = body(expect(answer, "this doesn't look like a Nextcloud server", |c| c == 200)?)?;
        let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let field = |v: &serde_json::Value| v.as_str().map(str::to_string);
        match (field(&json["login"]), field(&json["poll"]["endpoint"]), field(&json["poll"]["token"])) {
            (Some(url), Some(endpoint), Some(token)) if url.starts_with("http") => {
                let endpoint = as_safe_as(server, endpoint);
                Ok(SignIn { server: server.to_string(), url: as_safe_as(server, url), endpoint, token })
            }
            _ => Err(Error::Http { code: 200, message: "this doesn't look like a Nextcloud server".into() }),
        }
    }

    /// Asks once whether the user is done in the browser; `None`: not yet.
    pub fn poll(&self) -> Result<Option<Credentials>> {
        let answer = agent().post(&self.endpoint).send_form([("token", self.token.as_str())]).map_err(offline)?;
        if answer.status().as_u16() == 404 {
            return Ok(None);
        }
        let text = body(expect(answer, "sign-in", |c| c == 200)?)?;
        let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let field = |name: &str| json[name].as_str().map(str::to_string);
        match (field("server"), field("loginName"), field("appPassword")) {
            (Some(server), Some(login), Some(password)) => {
                Ok(Some(Credentials { server: as_safe_as(&self.server, server), login, password }))
            }
            _ => Err(Error::Http { code: 200, message: "the server's answer to the sign-in is incomplete".into() }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/remote.php/dav/files/me/Notes";

    #[test]
    fn parses_entries_relative_to_the_root() {
        let xml = r#"
<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns" xmlns:oc="http://owncloud.org/ns">
  <d:response>
    <d:href>/remote.php/dav/files/me/Notes/</d:href>
    <d:propstat>
      <d:prop>
        <d:getetag>&quot;68c9a1b2c3d4e&quot;</d:getetag>
        <d:getlastmodified>Wed, 17 Sep 2026 10:00:00 GMT</d:getlastmodified>
        <d:resourcetype><d:collection/></d:resourcetype>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
    <d:propstat>
      <d:prop><d:getcontentlength/><d:getcontenttype/></d:prop>
      <d:status>HTTP/1.1 404 Not Found</d:status>
    </d:propstat>
  </d:response>
  <d:response>
    <d:href>/remote.php/dav/files/me/Notes/ETH/AI%20Paper%20Club.md</d:href>
    <d:propstat>
      <d:prop>
        <d:getetag>"abc123"</d:getetag>
        <d:getlastmodified>Wed, 17 Sep 2026 10:05:00 GMT</d:getlastmodified>
        <d:resourcetype/>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
  <d:response>
    <d:href>/remote.php/dav/files/me/Notes/_archive/%23%20World%20Cup%202026%20%E2%80%94%20Predictions.md</d:href>
    <d:propstat>
      <d:prop><d:getetag>"z"</d:getetag><d:resourcetype/></d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
  <d:response>
    <d:href>/remote.php/dav/files/me/Notes/../../other.md</d:href>
    <d:propstat><d:prop><d:getetag>"x"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  </d:response>
</d:multistatus>"#;
        let e = parse_listing(xml, ROOT).unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!((e[0].path.as_str(), e[0].is_dir, e[0].etag.as_deref()), ("", true, Some("68c9a1b2c3d4e")));
        assert_eq!((e[1].path.as_str(), e[1].is_dir), ("ETH/AI Paper Club.md", false));
        assert_eq!(e[1].etag.as_deref(), Some("abc123"));
        assert_eq!(e[1].modified, 1789639500);
        assert_eq!(e[2].path, "_archive/# World Cup 2026 — Predictions.md");
    }

    #[test]
    fn a_page_that_is_no_listing_is_an_error() {
        assert!(parse_listing("<html><body>Maintenance<br></body></html>", ROOT).is_err());
        assert!(parse_listing("", ROOT).is_err());
    }

    #[test]
    fn etags_without_quotes() {
        for raw in ["\"abc\"", "W/\"abc\"", "abc"] {
            assert_eq!(plain_etag(raw), "abc");
        }
    }

    #[test]
    fn addresses_and_passwords() {
        assert_eq!(server_address(" cloud.example.org/ "), "https://cloud.example.org");
        assert_eq!(server_address("http://localhost:8080/index.php"), "http://localhost:8080");
        assert_eq!(as_safe_as("https://x.org", "http://x.org/a".into()), "https://x.org/a");
        assert_eq!(as_safe_as("http://x.lan", "http://x.lan/a".into()), "http://x.lan/a");
        assert_eq!(basic_auth("Aladdin", "open sesame"), "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
        assert_eq!(basic_auth("a", "bc"), "Basic YTpiYw==");
        assert_eq!(basic_auth("a", "b"), "Basic YTpi");
        assert_eq!(encode("Tags/Zürich #1.md"), "Tags/Z%C3%BCrich%20%231.md");
        let account = Account {
            server: "https://x.org/cloud/".into(),
            user: "me".into(),
            folder: "/Notes".into(),
            ..Default::default()
        };
        let c = Client::new(&account, "pw");
        assert_eq!(c.url("a b.md", false), "https://x.org/cloud/remote.php/dav/files/me/Notes/a%20b.md");
        assert_eq!(c.root_path, "/cloud/remote.php/dav/files/me/Notes");
    }
}
