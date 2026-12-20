//! The browser extension's way into the library: while the app is open it answers, on this computer only, the few
//! calls the extension makes to save pictures, GIFs and videos. In the extension's options, the server is
//! `http://127.0.0.1:8095` and the token is the one the app shows.
//!
//! The app owns the library, so whatever needs it is asked of the app (see [`Ask`]). Media are downloaded on threads
//! of their own and followed as jobs.

use std::{
    collections::{HashSet, VecDeque},
    fs,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, mpsc},
    thread,
    time::Duration,
};

use anyhow::{Context, anyhow};
use futures::channel::mpsc::UnboundedSender;
use serde_json::{Value, json};
use tiny_http::{Header, Method, Request, Response};
use url::Url;

use crate::{
    catalog::{Folder, Tile},
    links::{self, Done, Target},
    multipart,
    store::{Media, NewItem, Store, clean_name, new_id, normalize_tags},
};

/// Where the extension finds the app, unless `SECOND_MEDIA_BRAIN_PORT` says otherwise.
pub const PORT: u16 = 8095;
const JSON_LIMIT: u64 = 1 << 20;
const UPLOAD_LIMIT: u64 = 256 << 20;
const JOBS_KEPT: usize = 50;
const ANSWER_WAIT: Duration = Duration::from_secs(15);

pub fn port() -> u16 {
    std::env::var("SECOND_MEDIA_BRAIN_PORT")
        .or_else(|_| std::env::var("ABACUS_PORT"))
        .ok()
        .and_then(|port| port.parse().ok())
        .unwrap_or(PORT)
}

/// What the server needs of the app, which owns the library. A question carries the channel for its answer.
pub enum Ask {
    /// Folders and tags, for the extension's suggestions; None while no library is open.
    Library(Answer<Option<Snapshot>>),
    /// The folder at a path such as "Design / Logos", made when missing.
    Prepare(String, Answer<Result<Ready, String>>),
    /// Items the extension added to the library in `root`, to show.
    Added { root: PathBuf, tiles: Vec<Tile> },
}

pub type Answer<T> = mpsc::SyncSender<T>;

pub struct Snapshot {
    pub folders: Vec<Folder>,
    pub tags: Vec<String>,
}

/// Where an add goes, from the app: the library, the folder, and the media the library already holds.
pub struct Ready {
    pub root: PathBuf,
    pub folder: Option<String>,
    pub known: HashSet<String>,
}

/// The folder at `path`, a path from the top level such as "Design / Logos", found case-insensitively; those missing
/// along the path are made with `make`. An empty path is no folder.
pub fn resolve_folder(
    path: &str,
    folders: &[Folder],
    mut make: impl FnMut(&str, Option<&str>) -> anyhow::Result<Folder>,
) -> anyhow::Result<Option<String>> {
    let mut made: Vec<Folder> = Vec::new();
    let mut folder = None;
    for segment in path.split('/').map(str::trim).filter(|part| !part.is_empty()) {
        let name = clean_name(segment, 80);
        let parent = folder.take();
        let found = folders
            .iter()
            .chain(&made)
            .find(|folder| folder.parent == parent && folder.name.to_lowercase() == name.to_lowercase());
        folder = Some(match found {
            Some(found) => found.id.clone(),
            None => {
                let new = make(&name, parent.as_deref())?;
                made.push(new);
                made[made.len() - 1].id.clone()
            }
        });
    }
    Ok(folder)
}

/// The server the extension talks to, for as long as the app runs.
pub struct Server {
    port: u16,
    token: RwLock<String>,
    token_file: PathBuf,
    /// Why the extension can't reach the app, when it can't.
    problem: Option<String>,
    asks: UnboundedSender<Ask>,
    jobs: Arc<Jobs>,
}

impl Server {
    /// Starts answering on `port` of this computer, or any free port for 0. It returns even when that fails, with
    /// the reason as its problem: the app works without it.
    pub fn start(port: u16, token_file: &Path, asks: UnboundedSender<Ask>) -> Arc<Server> {
        let token = load_token(token_file).map_err(|err| format!("{err:#}"));
        let listening = token.clone().and_then(|_| listen(port));
        let (hand_over, handed) = mpsc::channel::<Arc<Server>>();
        let (port, problem) = match listening {
            Ok(http) => {
                let port = http.server_addr().to_ip().map_or(port, |address| address.port());
                let spawned = thread::Builder::new().name("extension".into()).spawn(move || {
                    let Ok(server) = handed.recv() else { return };
                    for request in http.incoming_requests() {
                        let server = server.clone();
                        // Each on its own thread: an upload being read mustn't hold up the next call.
                        let _ =
                            thread::Builder::new().name("extension-call".into()).spawn(move || server.respond(request));
                    }
                });
                (port, spawned.err().map(|err| format!("Couldn't start answering the extension: {err}")))
            }
            Err(problem) => (port, Some(problem)),
        };
        let server = Arc::new(Server {
            port,
            token: RwLock::new(token.unwrap_or_default()),
            token_file: token_file.to_path_buf(),
            problem,
            asks,
            jobs: Arc::default(),
        });
        // Only fails when the thread didn't start, which the problem already says.
        let _ = hand_over.send(server.clone());
        server
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn token(&self) -> String {
        self.token.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// A new token, which the extension needs from now on: the old one stops working.
    pub fn renew_token(&self) -> anyhow::Result<()> {
        let token = new_token(&self.token_file)?;
        *self.token.write().unwrap_or_else(PoisonError::into_inner) = token;
        Ok(())
    }

    fn respond(&self, mut request: Request) {
        let origin = header(&request, "origin").unwrap_or_default().to_string();
        let reply = self.route(&mut request).unwrap_or_else(Reply::failed);
        // A client that hung up before the answer has nobody left to tell.
        let _ = request.respond(reply.into_response(&origin));
    }

    fn route(&self, request: &mut Request) -> Result<Reply, Failure> {
        if !local_host(header(request, "host").unwrap_or_default(), self.port) {
            return Err(fail(403, "Second Media Brain answers only on this computer"));
        }
        let path = request.url().split('?').next().unwrap_or_default().to_string();
        let method = request.method().clone();
        if method == Method::Options {
            return Ok(Reply { status: 204, body: None });
        }
        self.authorize(request)?;
        match (&method, path.as_str()) {
            (Method::Get, "/api/autocomplete") => {
                let snapshot = self.snapshot()?;
                let folders: Vec<Value> = snapshot
                    .folders
                    .iter()
                    .map(|folder| json!({ "id": folder.id, "name": folder.name, "parentId": folder.parent }))
                    .collect();
                Ok(Reply::json(200, json!({ "folders": folders, "tags": snapshot.tags })))
            }
            (Method::Post, "/api/add") => self.add(request),
            (Method::Get, _) if path.starts_with("/api/jobs/") => {
                let id = &path["/api/jobs/".len()..];
                self.jobs.find(id, Job::json).map(|job| Reply::json(200, job)).ok_or_else(|| fail(404, "Not found"))
            }
            _ => Err(fail(404, "Not found")),
        }
    }

    /// The token comes as `Authorization: Bearer …`. Requiring it also keeps websites out: a page can't send that
    /// header to another origin without the leave this server only gives extensions.
    fn authorize(&self, request: &Request) -> Result<(), Failure> {
        let given = header(request, "authorization").and_then(|value| value.strip_prefix("Bearer ")).map(str::trim);
        let token = self.token.read().unwrap_or_else(PoisonError::into_inner);
        match given {
            Some(given) if !token.is_empty() && same(given, &token) => Ok(()),
            _ => Err(fail(401, "Authentication required")),
        }
    }

    fn ask<T>(&self, question: impl FnOnce(Answer<T>) -> Ask) -> Result<T, Failure> {
        let (answer, answered) = mpsc::sync_channel(1);
        self.asks.unbounded_send(question(answer)).map_err(|_| fail(503, "Second Media Brain is closing"))?;
        answered.recv_timeout(ANSWER_WAIT).map_err(|_| fail(503, "Second Media Brain didn't answer in time: try again"))
    }

    fn snapshot(&self) -> Result<Snapshot, Failure> {
        self.ask(Ask::Library)?.ok_or_else(|| fail(503, "No library is open in Second Media Brain"))
    }

    fn prepare(&self, folder: &str) -> Result<Ready, Failure> {
        self.ask(|answer| Ask::Prepare(folder.to_string(), answer))?.map_err(|err| fail(503, err))
    }

    /// `POST /api/add`: the address of a picture or video (or an X post), downloaded as a job; or the file itself,
    /// sent as a form, for media only the page could read.
    fn add(&self, request: &mut Request) -> Result<Reply, Failure> {
        let content_type = header(request, "content-type").unwrap_or_default().to_string();
        if content_type.to_ascii_lowercase().starts_with("multipart/form-data") {
            return self.upload(request, &content_type);
        }
        let body = read_body(request, JSON_LIMIT)?;
        let input: Value =
            serde_json::from_slice(&body).map_err(|err| fail(400, format!("The request isn't JSON: {err}")))?;
        let url = text(&input["url"]);
        let page = text(&input["pageUrl"]);
        let fallbacks: Vec<String> = match &input["fallbackUrls"] {
            Value::Array(urls) => urls.iter().map(text).filter(|url| !url.is_empty()).collect(),
            _ => Vec::new(),
        };
        for address in [&url, &page].into_iter().chain(&fallbacks).filter(|address| !address.is_empty()) {
            require_web(address)?;
        }
        let target = match links::targets(&url).as_slice() {
            [Target::Post(id)] => Target::Post(id.clone()),
            _ if !url.is_empty() => Target::Link(url),
            _ => return Err(fail(400, "Nothing to add: send the url of a picture or a video")),
        };
        let ready = self.prepare(&text(&input["folder"]))?;
        let id = self.jobs.start();
        let import = links::Import {
            root: ready.root.clone(),
            folder: ready.folder,
            known: ready.known,
            tags: parse_tags(&input["tags"]),
            name: some(text(&input["name"])),
            page: some(page),
            fallbacks,
        };
        let (jobs, asks, job, root) = (self.jobs.clone(), self.asks.clone(), id.clone(), ready.root);
        links::start(vec![target], import, move |done: Done| {
            jobs.record(&job, &done);
            if !done.added.is_empty() {
                let _ = asks.unbounded_send(Ask::Added { root: root.clone(), tiles: done.added });
            }
        })
        .map_err(|err| fail(500, format!("Couldn't start importing: {err}")))?;
        let job = self.jobs.find(&id, Job::json).unwrap_or_default();
        Ok(Reply::json(202, json!({ "job": job })))
    }

    /// One picture or video and its fields, as a form.
    fn upload(&self, request: &mut Request, content_type: &str) -> Result<Reply, Failure> {
        let boundary = multipart::boundary(content_type).ok_or_else(|| fail(400, "The form has no boundary"))?;
        let body = read_body(request, UPLOAD_LIMIT)?;
        let form =
            multipart::parse(&body, &boundary).map_err(|err| fail(400, format!("Couldn't read the form: {err}")))?;
        let field = |name: &str| form.fields.get(name).map_or("", |value| value.trim()).to_string();
        let [file] = form.files.as_slice() else { return Err(fail(400, "Send one file")) };
        let page = field("pageUrl");
        if !page.is_empty() {
            require_web(&page)?;
        }
        let ready = self.prepare(&field("folder"))?;
        let (stem, ext) = match file.name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), ext.to_string()),
            _ => (file.name.clone(), String::new()),
        };
        let item = NewItem {
            original_stem: (!stem.is_empty()).then(|| stem.clone()),
            name: some(field("name")).unwrap_or(if stem.is_empty() { "upload".into() } else { stem }),
            media: Some(Media::Bytes(file.data.to_vec())),
            ext,
            mime: some(file.content_type.clone()),
            source: "web",
            url: some(page),
            tags: parse_tags(&Value::String(field("tags"))),
            ..NewItem::default()
        };
        let tile =
            Store::open(&ready.root).add(item, ready.folder.as_deref()).map_err(|err| fail(400, format!("{err:#}")))?;
        let imported = usize::from(tile.is_some());
        if let Some(tile) = tile {
            let _ = self.asks.unbounded_send(Ask::Added { root: ready.root, tiles: vec![tile] });
        }
        let job = json!({ "id": null, "status": "done", "imported": imported, "skipped": 1 - imported, "failed": 0, "errors": [] });
        Ok(Reply::json(201, json!({ "job": job })))
    }
}

fn listen(port: u16) -> Result<tiny_http::Server, String> {
    tiny_http::Server::http(("127.0.0.1", port)).map_err(|err| {
        let in_use = err.downcast_ref::<io::Error>().is_some_and(|err| err.kind() == io::ErrorKind::AddrInUse);
        if in_use {
            format!("Another program uses port {port}, so the extension can't reach Second Media Brain")
        } else {
            format!("Couldn't answer the extension on port {port}: {err}")
        }
    })
}

/// The token the extension must send, kept in its own file so it lasts; made the first time.
fn load_token(file: &Path) -> anyhow::Result<String> {
    match fs::read_to_string(file) {
        Ok(text) if !text.trim().is_empty() => Ok(text.trim().to_string()),
        Ok(_) => new_token(file),
        Err(err) if err.kind() == io::ErrorKind::NotFound => new_token(file),
        Err(err) => Err(err).with_context(|| format!("reading the extension's token from {}", file.display())),
    }
}

/// `smb_` and 64 random hex digits.
fn new_token(file: &Path) -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|err| anyhow!("no random numbers for a token: {err}"))?;
    let token = format!("smb_{}", bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>());
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    fs::write(file, &token).with_context(|| format!("saving the extension's token in {}", file.display()))?;
    Ok(token)
}

/// The names this computer goes by. A website that points its own name at 127.0.0.1 still sends that name.
fn local_host(host: &str, port: u16) -> bool {
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|name| host.eq_ignore_ascii_case(&format!("{name}:{port}")))
}

/// Compares in the same time however much matches, so the token can't be guessed a character at a time.
fn same(given: &str, token: &str) -> bool {
    given.len() == token.len() && given.bytes().zip(token.bytes()).fold(0, |differ, (a, b)| differ | (a ^ b)) == 0
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request.headers().iter().find(|header| header.field.equiv(name)).map(|header| header.value.as_str())
}

fn read_body(request: &mut Request, limit: u64) -> Result<Vec<u8>, Failure> {
    let too_large = || fail(413, format!("Larger than {} MB", limit >> 20));
    if request.body_length().is_some_and(|length| length as u64 > limit) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    request
        .as_reader()
        .take(limit + 1)
        .read_to_end(&mut body)
        .map_err(|err| fail(400, format!("Couldn't read the request: {err}")))?;
    if body.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(body)
}

fn require_web(address: &str) -> Result<(), Failure> {
    match Url::parse(address) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => Ok(()),
        _ => {
            let shown: String = address.chars().take(80).collect();
            Err(fail(400, format!("Only http:// and https:// addresses can be added (got \"{shown}\")")))
        }
    }
}

fn text(value: &Value) -> String {
    value.as_str().map_or("", str::trim).to_string()
}

fn some(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// Tags as a list, or as words between commas.
fn parse_tags(value: &Value) -> Vec<String> {
    let tags: Vec<String> = match value {
        Value::String(text) => text.split(',').map(str::to_string).collect(),
        Value::Array(list) => list.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        _ => Vec::new(),
    };
    normalize_tags(&tags)
}

/// The downloads the extension started, newest last, as many as are kept.
#[derive(Default)]
struct Jobs(Mutex<VecDeque<Job>>);

#[derive(Default)]
struct Job {
    id: String,
    finished: bool,
    imported: usize,
    skipped: usize,
    errors: Vec<String>,
}

impl Jobs {
    fn lock(&self) -> MutexGuard<'_, VecDeque<Job>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&self) -> String {
        let id = new_id();
        let mut jobs = self.lock();
        jobs.push_back(Job { id: id.clone(), ..Job::default() });
        while jobs.len() > JOBS_KEPT {
            jobs.pop_front();
        }
        id
    }

    fn record(&self, id: &str, done: &Done) {
        let mut jobs = self.lock();
        let Some(job) = jobs.iter_mut().find(|job| job.id == id) else { return };
        job.imported += done.added.len();
        job.skipped += done.skipped;
        job.errors.extend(done.error.clone());
        job.finished = true;
    }

    fn find<T>(&self, id: &str, read: impl FnOnce(&Job) -> T) -> Option<T> {
        self.lock().iter().find(|job| job.id == id).map(read)
    }
}

impl Job {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "status": if self.finished { "done" } else { "running" },
            "imported": self.imported,
            "skipped": self.skipped,
            "failed": self.errors.len(),
            "errors": self.errors,
        })
    }
}

struct Failure {
    status: u16,
    message: String,
}

fn fail(status: u16, message: impl Into<String>) -> Failure {
    Failure { status, message: message.into() }
}

struct Reply {
    status: u16,
    body: Option<Value>,
}

impl Reply {
    fn json(status: u16, value: Value) -> Reply {
        Reply { status, body: Some(value) }
    }

    fn failed(failure: Failure) -> Reply {
        Reply::json(failure.status, json!({ "error": failure.message }))
    }

    fn into_response(self, origin: &str) -> Response<Cursor<Vec<u8>>> {
        let bytes = self.body.map(|value| value.to_string().into_bytes()).unwrap_or_default();
        let mut headers =
            vec![("content-type", "application/json; charset=utf-8".to_string()), ("cache-control", "no-store".into())];
        // An extension calls from an origin of its own. Any other origin, a website's, gets no leave to call.
        let extension = ["chrome-extension://", "moz-extension://"].iter().any(|scheme| origin.starts_with(scheme));
        if extension {
            headers.extend([
                ("access-control-allow-origin", origin.to_string()),
                ("vary", "origin".to_string()),
                ("access-control-allow-headers", "authorization, content-type".to_string()),
                ("access-control-allow-methods", "GET, POST, OPTIONS".to_string()),
                ("access-control-max-age", "86400".to_string()),
                // Chrome asks this before letting a less private origin call this computer.
                ("access-control-allow-private-network", "true".to_string()),
            ]);
        }
        let mut response = Response::from_data(bytes).with_status_code(self.status);
        for (name, value) in headers {
            if let Ok(header) = Header::from_bytes(name, value) {
                response.add_header(header);
            }
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use futures::{StreamExt, channel::mpsc::unbounded};

    use super::*;
    use crate::catalog;

    fn folder(id: &str, name: &str, parent: Option<&str>) -> Folder {
        Folder { id: id.into(), name: name.into(), parent: parent.map(str::to_string), color: None }
    }

    #[test]
    fn a_folder_path_finds_folders_and_makes_the_missing_ones() {
        let folders = [folder("d", "Design", None), folder("l", "Logos", Some("d")), folder("x", "Logos", None)];
        let mut made = Vec::new();
        let mut make = |name: &str, parent: Option<&str>| {
            made.push(folder(&format!("new{}", made.len() + 1), name, parent));
            anyhow::Ok(made[made.len() - 1].clone())
        };
        assert_eq!(resolve_folder(" design /LOGOS ", &folders, &mut make).unwrap().as_deref(), Some("l"));
        let deeper = resolve_folder("Design / Logos / Old / Gone?", &folders, &mut make).unwrap();
        assert_eq!(deeper.as_deref(), Some("new2"));
        assert_eq!(
            made,
            [folder("new1", "Old", Some("l")), folder("new2", "Gone", Some("new1"))],
            "names are cleaned as the web app cleans them"
        );
        let mut make = |name: &str, parent: Option<&str>| anyhow::Ok(folder("other", name, parent));
        assert_eq!(resolve_folder(" / ", &folders, &mut make).unwrap(), None);
    }

    #[test]
    fn tags_hosts_and_tokens() {
        assert_eq!(parse_tags(&json!(["a", " b ", "A"])), ["a", "b"]);
        assert_eq!(parse_tags(&json!("one, two ,,three")), ["one", "two", "three"]);
        assert!(parse_tags(&json!(null)).is_empty());
        assert!(local_host("localhost:8095", 8095) && local_host("127.0.0.1:8095", 8095));
        assert!(!local_host("evil.example:8095", 8095) && !local_host("127.0.0.1:80", 8095));
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
    }

    /// A server on a free port, with an app that answers from a library of its own, and what the app was told.
    struct Running {
        server: Arc<Server>,
        library: tempfile::TempDir,
        shown: mpsc::Receiver<Vec<Tile>>,
    }

    impl Running {
        fn start() -> Running {
            let library = tempfile::tempdir().unwrap();
            let root = crate::store::create_library(library.path()).unwrap();
            let (asks, mut questions) = unbounded::<Ask>();
            let server = Server::start(0, &library.path().join("token"), asks);
            assert_eq!(server.problem(), None);
            // The HTTP response can arrive before the test app handles Ask::Added.
            let (told, shown) = mpsc::channel();
            thread::spawn(move || {
                let store = Store::open(&root);
                let mut folders = Vec::new();
                while let Some(ask) = futures::executor::block_on(questions.next()) {
                    match ask {
                        Ask::Library(answer) => {
                            let _ = answer.send(Some(Snapshot { folders: folders.clone(), tags: vec!["red".into()] }));
                        }
                        Ask::Prepare(path, answer) => {
                            let mut made = Vec::new();
                            let resolved = resolve_folder(&path, &folders, |name, parent| {
                                made.push(store.create_folder(name, parent)?);
                                Ok(made[made.len() - 1].clone())
                            });
                            folders.extend(made);
                            let ready = resolved.map_err(|err| err.to_string()).map(|folder| Ready {
                                root: root.clone(),
                                folder,
                                known: HashSet::new(),
                            });
                            let _ = answer.send(ready);
                        }
                        Ask::Added { tiles, .. } => {
                            let _ = told.send(tiles);
                        }
                    }
                }
            });
            Running { server, library, shown }
        }

        fn call(&self, method: &str, path: &str, token: Option<&str>, body: Option<(&str, Vec<u8>)>) -> (u16, Value) {
            let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
            let url = format!("{}{path}", self.server.url());
            let authorization = token.map(|token| format!("Bearer {token}"));
            let mut response = match (method, body) {
                ("OPTIONS", _) => {
                    let response = agent.options(&url).header("origin", "chrome-extension://abc").call().unwrap();
                    return (response.status().as_u16(), Value::Null);
                }
                (_, None) => {
                    let mut request = agent.get(&url);
                    if let Some(authorization) = &authorization {
                        request = request.header("authorization", authorization);
                    }
                    request.call().unwrap()
                }
                (_, Some((content_type, bytes))) => {
                    let mut request = agent.post(&url).header("content-type", content_type);
                    if let Some(authorization) = &authorization {
                        request = request.header("authorization", authorization);
                    }
                    request.send(&bytes[..]).unwrap()
                }
            };
            let status = response.status().as_u16();
            let text = response.body_mut().read_to_string().unwrap();
            (status, serde_json::from_str(&text).unwrap_or(Value::Null))
        }

        fn added(&self) -> Tile {
            let tiles = self.shown.recv_timeout(Duration::from_secs(5)).expect("the app receives the import");
            tiles.into_iter().next().expect("the app shows the picture")
        }

        fn add(&self, body: Value) -> (u16, Value) {
            let json = Some(("application/json", body.to_string().into_bytes()));
            self.call("POST", "/api/add", Some(&self.server.token()), json)
        }

        fn job(&self, id: &str) -> Value {
            let token = self.server.token();
            (0..100)
                .find_map(|_| {
                    let (_, job) = self.call("GET", &format!("/api/jobs/{id}"), Some(&token), None);
                    if job["status"] == "done" {
                        return Some(job);
                    }
                    thread::sleep(Duration::from_millis(50));
                    None
                })
                .expect("the job finishes")
        }
    }

    fn png() -> Vec<u8> {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(6, 4, image::Rgba([0, 128, 255, 255]))
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut png))
            .unwrap();
        png
    }

    /// A website on a free port: pictures, a page, and the Referer each request came with.
    fn site() -> (String, Arc<Mutex<Vec<String>>>) {
        let http = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let site = format!("http://127.0.0.1:{}", http.server_addr().to_ip().unwrap().port());
        let referers = Arc::new(Mutex::new(Vec::new()));
        let seen = referers.clone();
        thread::spawn(move || {
            for request in http.incoming_requests() {
                seen.lock().unwrap().push(header(&request, "referer").unwrap_or_default().to_string());
                let (body, kind, status) = match request.url() {
                    "/big.png" => (b"gone".to_vec(), "text/plain", 404),
                    "/page" => (b"<html><title>A page</title></html>".to_vec(), "text/html", 200),
                    _ => (png(), "image/png", 200),
                };
                let response = Response::from_data(body)
                    .with_status_code(status)
                    .with_header(Header::from_bytes("content-type", kind).unwrap());
                let _ = request.respond(response);
            }
        });
        (site, referers)
    }

    #[test]
    fn the_extension_must_bring_the_token() {
        let running = Running::start();
        let token = running.server.token();
        assert!(token.starts_with("smb_") && token.len() == 68);
        assert_eq!(running.call("GET", "/api/autocomplete", None, None).0, 401);
        assert_eq!(running.call("GET", "/api/autocomplete", Some("smb_wrong"), None).0, 401);
        let (status, suggestions) = running.call("GET", "/api/autocomplete", Some(&token), None);
        assert_eq!((status, &suggestions["tags"]), (200, &json!(["red"])));
        assert_eq!(running.call("GET", "/api/items", Some(&token), None).0, 404);
        assert_eq!(running.call("GET", "/api/jobs/nothing", Some(&token), None).0, 404);
        assert_eq!(running.call("OPTIONS", "/api/add", None, None).0, 204);

        running.server.renew_token().unwrap();
        assert_eq!(running.call("GET", "/api/autocomplete", Some(&token), None).0, 401, "the old token stops working");
        assert_eq!(running.call("GET", "/api/autocomplete", Some(&running.server.token()), None).0, 200);
        let kept = fs::read_to_string(running.library.path().join("token")).unwrap();
        assert_eq!(kept, running.server.token(), "the token lasts past a restart");
    }

    #[test]
    fn a_picture_from_a_page_is_fetched_with_the_page_as_referer() {
        let (site, referers) = site();
        let running = Running::start();
        let (status, answer) = running.add(json!({
            "url": format!("{site}/big.png"),
            "fallbackUrls": [format!("{site}/small.png")],
            "pageUrl": "https://example.com/gallery",
            "name": "A blue box",
            "tags": ["blue"],
            "folder": "Saved / Blue",
        }));
        assert_eq!(status, 202, "{answer}");
        let job = running.job(answer["job"]["id"].as_str().unwrap());
        assert_eq!((&job["imported"], &job["failed"]), (&json!(1), &json!(0)), "{job}");
        assert_eq!(*referers.lock().unwrap(), ["https://example.com/gallery", "https://example.com/gallery"]);
        let tile = running.added();
        assert_eq!(
            (tile.name.as_str(), tile.kind.as_str(), tile.tags.clone()),
            ("A blue box", "image", vec!["blue".into()])
        );
        assert_eq!(tile.url.as_deref(), Some("https://example.com/gallery"));
        assert_eq!(tile.media_url.as_deref(), Some(format!("{site}/small.png").as_str()));
        let catalog = catalog::load(running.library.path(), None).unwrap();
        let blue = catalog.folders.iter().find(|folder| folder.name == "Blue").expect("the folder named is made");
        assert_eq!(tile.folders, std::slice::from_ref(&blue.id));
    }

    #[test]
    fn a_page_note_or_other_address_is_refused() {
        let (site, _) = site();
        let running = Running::start();
        let (status, answer) = running.add(json!({ "url": format!("{site}/page") }));
        assert_eq!(status, 202);
        let job = running.job(answer["job"]["id"].as_str().unwrap());
        assert_eq!((&job["imported"], &job["failed"]), (&json!(0), &json!(1)), "{job}");
        assert!(job["errors"][0].as_str().unwrap().contains("not a picture or a video"), "{job}");
        assert_eq!(running.add(json!({ "text": "a note" })).0, 400);
        assert_eq!(running.add(json!({ "url": "ftp://example.com/file.png" })).0, 400);
        assert!(matches!(running.shown.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    #[test]
    fn media_only_the_page_could_read_come_as_a_form() {
        let running = Running::start();
        let boundary = "----second-media-brain";
        let form = |name: &str, kind: &str, data: &[u8]| {
            let mut form = Vec::new();
            for (field, value) in [("pageUrl", "https://example.com/page"), ("folder", "inbox"), ("tags", "a,b")] {
                write!(form, "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n")
                    .unwrap();
            }
            write!(
                form,
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: \
                 {kind}\r\n\r\n"
            )
            .unwrap();
            form.extend(data);
            write!(form, "\r\n--{boundary}--\r\n").unwrap();
            form
        };
        let token = running.server.token();
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let (status, answer) = running.call(
            "POST",
            "/api/add",
            Some(&token),
            Some((&content_type, form("image.png", "image/png", &png()))),
        );
        assert_eq!((status, &answer["job"]["status"]), (201, &json!("done")), "{answer}");
        let tile = running.added();
        assert_eq!((tile.kind.as_str(), tile.width, tile.tags.len()), ("image", Some(6), 2));
        assert_eq!(tile.url.as_deref(), Some("https://example.com/page"));

        let (_, duplicate) = running.call(
            "POST",
            "/api/add",
            Some(&token),
            Some((&content_type, form("image.png", "image/png", &png()))),
        );
        assert_eq!(duplicate["job"]["skipped"], 1);
        assert_eq!(duplicate["job"]["imported"], 0);
        assert!(matches!(running.shown.try_recv(), Err(mpsc::TryRecvError::Empty)));

        let document = form("notes.pdf", "application/pdf", b"%PDF-1.4");
        assert_eq!(running.call("POST", "/api/add", Some(&token), Some((&content_type, document))).0, 400);
    }

    #[test]
    fn a_port_already_taken_is_said_so() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let (asks, _questions) = unbounded::<Ask>();
        let server = Server::start(port, &dir.path().join("token"), asks);
        let problem = server.problem().expect("the port is taken");
        assert!(problem.contains(&format!("Another program uses port {port}")), "{problem}");
    }
}
