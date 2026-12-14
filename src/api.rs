//! The browser extension's way into the library. The Second Media Brain extension for Chrome saves through the web server's API;
//! while the app is open, it answers the part of that API the extension uses, on this computer only. In the
//! extension's options, the Server URL is `http://127.0.0.1:8095` and the API token is the one the app shows.
//!
//! The app owns the library, so whatever needs it is asked of the app (see [`Ask`]). Links are fetched on threads of
//! their own and followed as jobs, as the server does.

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
use second_media_brain_core::Millis;
use serde_json::{Value, json};
use tiny_http::{Header, Method, Request, Response};
use url::Url;

use crate::{
    appearance::Appearance,
    catalog::{Folder, Tile},
    links::{self, Done, Target},
    multipart,
    store::{Media, NewItem, Store, clean_name, kind_of, new_id, normalize_tags},
};

/// Where the extension finds the app, unless `SECOND_MEDIA_BRAIN_PORT` says otherwise. Not the web server's 8080, so both can run.
pub const PORT: u16 = 8095;
const JSON_LIMIT: u64 = 10 << 20;
const UPLOAD_LIMIT: u64 = 256 << 20;
const JOBS_KEPT: usize = 50;
const ANSWER_WAIT: Duration = Duration::from_secs(15);
/// The sources a client may name, as the server allows them.
const SOURCES: [&str; 6] = ["api", "web", "upload", "x", "social", "arena"];

pub fn port() -> u16 {
    std::env::var("SECOND_MEDIA_BRAIN_PORT")
        .or_else(|_| std::env::var("ABACUS_PORT"))
        .ok()
        .and_then(|port| port.parse().ok())
        .unwrap_or(PORT)
}

/// What the server needs of the app, which owns the library. A question carries the channel for its answer.
pub enum Ask {
    /// Folders, tags and the look, for the extension's suggestions and theme; None while no library is open.
    Library(Answer<Option<Snapshot>>),
    /// An add made ready: its folder found, or made when missing.
    Prepare(Destination, Answer<Result<Ready, String>>),
    /// Items the extension added to the library in `root`, to show.
    Added { root: PathBuf, tiles: Vec<Tile> },
    /// The window, brought forward: the extension's "Open Second Media Brain".
    Show,
}

pub type Answer<T> = mpsc::SyncSender<T>;

pub struct Snapshot {
    pub folders: Vec<Folder>,
    pub tags: Vec<String>,
    pub appearance: Appearance,
}

/// The folder an add names: by id, or by a path from the top level such as "Design / Logos".
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Destination {
    pub id: Option<String>,
    pub path: String,
}

#[derive(Debug, Default)]
pub struct Resolved {
    pub folder: Option<String>,
    pub warnings: Vec<String>,
}

impl Destination {
    /// Finds the folder as the server does, making those missing along the path with `make`. An id that no longer
    /// exists, from before its folder was deleted, saves without a folder rather than failing.
    pub fn resolve(
        &self,
        folders: &[Folder],
        mut make: impl FnMut(&str, Option<&str>) -> anyhow::Result<Folder>,
    ) -> anyhow::Result<Resolved> {
        let mut resolved = Resolved::default();
        let mut made: Vec<Folder> = Vec::new();
        let segments: Vec<&str> = self.path.split('/').map(str::trim).filter(|part| !part.is_empty()).collect();
        if let Some(id) = &self.id {
            if folders.iter().any(|folder| &folder.id == id) {
                resolved.folder = Some(id.clone());
                return Ok(resolved);
            }
            if segments.is_empty() {
                resolved.warnings.push("The folder no longer exists, so this was saved without one".into());
                return Ok(resolved);
            }
        }
        for segment in segments {
            let name = clean_name(segment, 80);
            let parent = resolved.folder.take();
            let found = folders
                .iter()
                .chain(&made)
                .find(|folder| folder.parent == parent && folder.name.to_lowercase() == name.to_lowercase());
            resolved.folder = Some(match found {
                Some(folder) => folder.id.clone(),
                None => {
                    let folder = make(&name, parent.as_deref())?;
                    let id = folder.id.clone();
                    made.push(folder);
                    id
                }
            });
        }
        Ok(resolved)
    }
}

/// Where an add goes, from the app: the library, the folder, and the media the library already holds.
pub struct Ready {
    pub root: PathBuf,
    pub folder: Option<String>,
    pub known: HashSet<String>,
    pub warnings: Vec<String>,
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
                        // Each on its own thread: an add that waits for its links mustn't hold up the next call.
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
        let url = request.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((&url, ""));
        let method = request.method().clone();
        match (&method, path) {
            (Method::Options, _) => return Ok(Reply { status: 204, body: Body::Nothing }),
            (Method::Get, "/api/health") => return Ok(Reply::json(200, json!({ "ok": true }))),
            (Method::Get, "/") => return Ok(self.welcome(request)),
            _ if !path.starts_with("/api/") => return Err(fail(404, "Not found")),
            _ => {}
        }
        self.authorize(request)?;
        match (&method, path) {
            (Method::Get, "/api/bootstrap") => {
                Ok(Reply::json(200, json!({ "folders": folders_json(&self.snapshot()?) })))
            }
            (Method::Get, "/api/autocomplete") => {
                let snapshot = self.snapshot()?;
                Ok(Reply::json(200, json!({ "folders": folders_json(&snapshot), "tags": snapshot.tags })))
            }
            (Method::Get, "/api/settings/appearance") => Ok(Reply::json(200, self.snapshot()?.appearance.resolved())),
            (Method::Post, "/api/add" | "/api/v1/add") => self.add(request, query),
            (Method::Get, _) if path.starts_with("/api/jobs/") => {
                let id = &path["/api/jobs/".len()..];
                self.jobs.find(id, Job::json).map(|job| Reply::json(200, job)).ok_or_else(|| fail(404, "Not found"))
            }
            _ => Err(fail(404, "Not found")),
        }
    }

    /// The token comes as the extension sends it, `Authorization: Bearer …`, or as `X-API-Key`. Requiring it also
    /// keeps websites out: a page can't send either header to another origin without the leave this server only
    /// gives extensions.
    fn authorize(&self, request: &Request) -> Result<(), Failure> {
        let given = header(request, "authorization")
            .and_then(|value| value.strip_prefix("Bearer "))
            .or_else(|| header(request, "x-api-key"))
            .map(str::trim);
        let token = self.token.read().unwrap_or_else(PoisonError::into_inner);
        match given {
            Some(given) if !token.is_empty() && same(given, &token) => Ok(()),
            _ => Err(fail(401, "Authentication required")),
        }
    }

    /// The page the extension's "Open Second Media Brain" opens, which also brings the window forward. Only a page opened by
    /// hand or by the extension does: one a website embeds or links to says where it came from.
    fn welcome(&self, request: &Request) -> Reply {
        if header(request, "sec-fetch-site") == Some("none") {
            let _ = self.asks.unbounded_send(Ask::Show);
        }
        Reply { status: 200, body: Body::Html(WELCOME) }
    }

    fn ask<T>(&self, question: impl FnOnce(Answer<T>) -> Ask) -> Result<T, Failure> {
        let (answer, answered) = mpsc::sync_channel(1);
        self.asks.unbounded_send(question(answer)).map_err(|_| fail(503, "Second Media Brain is closing"))?;
        answered.recv_timeout(ANSWER_WAIT).map_err(|_| fail(503, "Second Media Brain didn't answer in time: try again"))
    }

    fn snapshot(&self) -> Result<Snapshot, Failure> {
        self.ask(Ask::Library)?.ok_or_else(|| fail(503, "No library is open in Second Media Brain"))
    }

    fn prepare(&self, destination: &Destination) -> Result<Ready, Failure> {
        self.ask(|answer| Ask::Prepare(destination.clone(), answer))?.map_err(|err| fail(503, err))
    }

    fn show(&self, root: &Path, tiles: Vec<Tile>) {
        // Only fails while the app closes, when there is nothing left to show them in.
        let _ = self.asks.unbounded_send(Ask::Added { root: root.to_path_buf(), tiles });
    }

    /// `POST /api/add`: links, which become a job, a note, or one file sent as a form.
    fn add(&self, request: &mut Request, query: &str) -> Result<Reply, Failure> {
        let content_type = header(request, "content-type").unwrap_or_default().to_string();
        if content_type.to_ascii_lowercase().starts_with("multipart/form-data") {
            return self.upload(request, &content_type);
        }
        let body = read_body(request, JSON_LIMIT)?;
        let input: Value = if body.trim_ascii().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&body).map_err(|err| fail(400, format!("The request isn't JSON: {err}")))?
        };
        let add = AddRequest::read(&input, query)?;
        let text = [add.url.as_str()].into_iter().chain(add.urls.iter().map(String::as_str)).chain([add.text.as_str()]);
        let targets = links::targets(&text.filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n"));
        if targets.is_empty() {
            return self.add_note(add);
        }
        let ready = self.prepare(&add.destination)?;
        let fallbacks = match targets.as_slice() {
            [Target::Link(only)] => add.fallbacks.into_iter().filter(|url| url != only).collect(),
            _ => Vec::new(),
        };
        let id = self.jobs.start(&targets);
        let import = links::Import {
            root: ready.root.clone(),
            folder: ready.folder,
            known: ready.known,
            tags: add.tags,
            notes: some(add.notes),
            name: some(add.name),
            page: some(add.page),
            fallbacks,
        };
        let (jobs, asks, job, root) = (self.jobs.clone(), self.asks.clone(), id.clone(), ready.root);
        let worker = links::start(targets, import, move |done: Done| {
            jobs.record(&job, &done);
            if !done.added.is_empty() {
                let _ = asks.unbounded_send(Ask::Added { root: root.clone(), tiles: done.added });
            }
        })
        .map_err(|err| fail(500, format!("Couldn't start importing: {err}")))?;
        if !add.wait {
            let body = self.jobs.find(&id, |job| job.response(&ready.warnings)).unwrap_or_default();
            return Ok(Reply::json(202, body));
        }
        // Every link has been delivered once the import's thread is done, panicked or not.
        let _ = worker.join();
        let (body, status) = self
            .jobs
            .find(&id, |job| {
                let status = match (job.imported, job.skipped, job.failed) {
                    (0, 0, failed) if failed > 0 => 502,
                    (0, _, _) => 200,
                    _ => 201,
                };
                (job.response(&ready.warnings), status)
            })
            .ok_or_else(|| fail(500, "The import's record went missing"))?;
        Ok(Reply::json(status, body))
    }

    /// Text without links, or only notes: a card, named after its first line unless a name came with it.
    fn add_note(&self, add: AddRequest) -> Result<Reply, Failure> {
        if add.links_only {
            return Err(fail(400, "No links found"));
        }
        let title = [add.name.as_str(), first_line(&add.text), first_line(&add.notes)]
            .into_iter()
            .find(|title| !title.is_empty())
            .ok_or_else(|| fail(400, "Nothing to add: send url, urls, text, name, or notes"))?
            .to_string();
        let ready = self.prepare(&add.destination)?;
        let item = NewItem {
            kind: Some("bookmark"),
            name: title,
            text: some(add.text),
            notes: some(add.notes),
            source: source(&add.source, "api"),
            tags: add.tags,
            ..NewItem::default()
        };
        let tile = Store::open(&ready.root).add(item, ready.folder.as_deref()).map_err(failed)?;
        let body = added(vec![item_json(&tile)], &ready.warnings);
        self.show(&ready.root, vec![tile]);
        Ok(Reply::json(201, body))
    }

    /// One file and its fields, as a form: what the extension sends for screenshots and pictures only the page
    /// could read.
    fn upload(&self, request: &mut Request, content_type: &str) -> Result<Reply, Failure> {
        let boundary = multipart::boundary(content_type).ok_or_else(|| fail(400, "The form has no boundary"))?;
        let body = read_body(request, UPLOAD_LIMIT)?;
        let form =
            multipart::parse(&body, &boundary).map_err(|err| fail(400, format!("Couldn't read the form: {err}")))?;
        let field = |name: &str| form.fields.get(name).map_or("", |value| value.trim()).to_string();
        let mut files = form.files.iter().filter(|file| file.field != "thumb");
        let file = files.next().ok_or_else(|| fail(400, "No file"))?;
        if files.next().is_some() {
            return Err(fail(400, "One file per request"));
        }
        let (url, page) = (field("url"), field("pageUrl"));
        for address in [&url, &page].into_iter().filter(|address| !address.is_empty()) {
            require_web(address)?;
        }
        let ready = self.prepare(&Destination { id: some(field("folderId")), path: field("folder") })?;
        let (stem, ext) = match file.name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), ext.to_ascii_lowercase()),
            _ => (file.name.clone(), String::new()),
        };
        let video = kind_of(&ext) == "video" || file.content_type.starts_with("video/");
        let number = |name: &str| field(name).parse::<f64>().ok().filter(|value| value.is_finite() && *value > 0.);
        let item = NewItem {
            name: some(field("name")).unwrap_or(if stem.is_empty() { "upload".into() } else { stem }),
            kind: video.then_some("video"),
            media: Some(Media::Bytes(file.data.to_vec())),
            ext,
            mime: some(file.content_type.clone()),
            source: source(&field("source"), "upload"),
            url: some(url.clone()).or(some(page)),
            // The page a screenshot shows isn't its media: saving that page later must still work.
            media_url: some(url),
            width: number("width").map(|width| width as u32),
            height: number("height").map(|height| height as u32),
            duration: number("duration"),
            poster: form.files.iter().find(|file| file.field == "thumb").map(|thumb| thumb.data.to_vec()),
            tags: parse_tags(&Value::String(field("tags"))),
            notes: some(field("notes")),
            ..NewItem::default()
        };
        let tile = Store::open(&ready.root).add(item, ready.folder.as_deref()).map_err(failed)?;
        let body = added(vec![item_json(&tile)], &ready.warnings);
        self.show(&ready.root, vec![tile]);
        Ok(Reply::json(201, body))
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

/// What `POST /api/add` sends as JSON.
struct AddRequest {
    url: String,
    urls: Vec<String>,
    text: String,
    notes: String,
    name: String,
    page: String,
    fallbacks: Vec<String>,
    tags: Vec<String>,
    destination: Destination,
    source: String,
    /// Answer once the links are imported, rather than with the job that imports them.
    wait: bool,
    links_only: bool,
}

impl AddRequest {
    fn read(input: &Value, query: &str) -> Result<AddRequest, Failure> {
        let asked = |value: &str| !matches!(value, "" | "false" | "0");
        let query_async = query.split('&').filter_map(|pair| pair.strip_prefix("async=")).any(asked);
        let add = AddRequest {
            url: text(&input["url"]),
            urls: texts(&input["urls"]),
            text: text(&input["text"]),
            notes: text(&input["notes"]),
            name: text(&input["name"]),
            page: text(&input["pageUrl"]),
            fallbacks: texts(&input["fallbackUrls"]),
            tags: parse_tags(&input["tags"]),
            destination: Destination { id: some(text(&input["folderId"])), path: text(&input["folder"]) },
            source: text(&input["source"]),
            wait: !(truthy(&input["async"]) || query_async),
            links_only: truthy(&input["linksOnly"]),
        };
        let addresses = [&add.url, &add.page].into_iter().chain(&add.urls).chain(&add.fallbacks);
        for address in addresses.filter(|address| !address.is_empty()) {
            require_web(address)?;
        }
        Ok(add)
    }
}

fn require_web(address: &str) -> Result<(), Failure> {
    match Url::parse(address) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => Ok(()),
        _ => {
            let shown: String = address.chars().take(80).collect();
            Err(fail(400, format!("Only http:// and https:// links can be added (got \"{shown}\")")))
        }
    }
}

fn text(value: &Value) -> String {
    value.as_str().map_or("", str::trim).to_string()
}

/// One string or a list of them.
fn texts(value: &Value) -> Vec<String> {
    match value {
        Value::Array(values) => values.iter().map(text).filter(|value| !value.is_empty()).collect(),
        value => some(text(value)).into_iter().collect(),
    }
}

/// As JavaScript reads `if (value)`.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// Tags as the server takes them: a list, a JSON list in a string, or words between commas.
fn parse_tags(value: &Value) -> Vec<String> {
    let tags: Vec<String> = match value {
        Value::String(text) if text.trim_start().starts_with('[') => match serde_json::from_str(text) {
            Ok(Value::Array(list)) => list.iter().map(text_of).collect(),
            _ => text.split(',').map(str::to_string).collect(),
        },
        Value::String(text) => text.split(',').map(str::to_string).collect(),
        Value::Array(list) => list.iter().map(text_of).collect(),
        _ => Vec::new(),
    };
    normalize_tags(&tags)
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

fn first_line(text: &str) -> &str {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("")
}

fn some(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn source(asked: &str, otherwise: &'static str) -> &'static str {
    SOURCES.into_iter().find(|known| *known == asked).unwrap_or(otherwise)
}

fn folders_json(snapshot: &Snapshot) -> Value {
    snapshot
        .folders
        .iter()
        .map(|folder| json!({ "id": folder.id, "name": folder.name, "parentId": folder.parent }))
        .collect()
}

fn item_json(tile: &Tile) -> Value {
    json!({
        "id": tile.id,
        "name": tile.name,
        "type": tile.kind,
        "url": tile.url,
        "folderIds": tile.folders,
        "tags": tile.tags,
        "createdAt": tile.created,
    })
}

/// The answer to an add that saved items straight away, as the server words it.
fn added(items: Vec<Value>, warnings: &[String]) -> Value {
    json!({
        "ok": true,
        "pending": false,
        "created": items.len(),
        "skipped": 0,
        "failed": 0,
        "warnings": warnings,
        "items": items,
        "job": null,
    })
}

/// Imports the extension started, newest last, as many as the server keeps.
#[derive(Default)]
struct Jobs(Mutex<VecDeque<Job>>);

struct Job {
    id: String,
    created: i64,
    finished: Option<i64>,
    done: usize,
    imported: usize,
    skipped: usize,
    failed: usize,
    entries: Vec<Entry>,
    /// What it added, for an add that waits to answer.
    items: Vec<Value>,
}

/// One link of a job.
struct Entry {
    label: String,
    kind: &'static str,
    state: &'static str,
    error: Option<String>,
    items: Vec<String>,
}

impl Jobs {
    fn lock(&self) -> MutexGuard<'_, VecDeque<Job>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&self, targets: &[Target]) -> String {
        let entries = targets
            .iter()
            .map(|target| Entry {
                label: target.label(),
                kind: if matches!(target, Target::Post(_)) { "x" } else { "url" },
                state: "pending",
                error: None,
                items: Vec::new(),
            })
            .collect();
        let job = Job {
            id: new_id(),
            created: Millis::now().0,
            finished: None,
            done: 0,
            imported: 0,
            skipped: 0,
            failed: 0,
            entries,
            items: Vec::new(),
        };
        let id = job.id.clone();
        let mut jobs = self.lock();
        jobs.push_back(job);
        while jobs.len() > JOBS_KEPT {
            jobs.pop_front();
        }
        id
    }

    fn record(&self, id: &str, done: &Done) {
        let mut jobs = self.lock();
        let Some(job) = jobs.iter_mut().find(|job| job.id == id) else { return };
        let Some(entry) = job.entries.get_mut(done.at) else { return };
        entry.items = done.added.iter().map(|tile| tile.id.clone()).collect();
        entry.error = done.error.clone();
        entry.state = match &done.error {
            Some(_) => "error",
            None if done.added.is_empty() && done.skipped > 0 => "skipped",
            None => "done",
        };
        job.failed += usize::from(done.error.is_some());
        job.imported += done.added.len();
        job.skipped += done.skipped;
        job.items.extend(done.added.iter().map(item_json));
        job.done += 1;
        if job.done == job.entries.len() {
            job.finished = Some(Millis::now().0);
        }
    }

    fn find<T>(&self, id: &str, read: impl FnOnce(&Job) -> T) -> Option<T> {
        self.lock().iter().find(|job| job.id == id).map(read)
    }
}

impl Job {
    fn json(&self) -> Value {
        let entries: Vec<Value> = self
            .entries
            .iter()
            .map(|entry| {
                json!({
                    "label": entry.label,
                    "kind": entry.kind,
                    "state": entry.state,
                    "error": entry.error,
                    "itemIds": entry.items,
                })
            })
            .collect();
        let mut job = json!({
            "id": self.id,
            "status": if self.finished.is_some() { "done" } else { "running" },
            "createdAt": self.created,
            "total": self.entries.len(),
            "done": self.done,
            "imported": self.imported,
            "skipped": self.skipped,
            "failed": self.failed,
            "entries": entries,
        });
        if let Some(finished) = self.finished {
            job["finishedAt"] = finished.into();
        }
        job
    }

    /// The answer to the add that started it, as the server words it.
    fn response(&self, warnings: &[String]) -> Value {
        let errors: Vec<String> = self
            .entries
            .iter()
            .filter_map(|entry| entry.error.as_ref().map(|error| format!("{}: {error}", entry.label)))
            .collect();
        let mut body = json!({
            "ok": self.failed == 0,
            "pending": self.finished.is_none(),
            "created": self.imported,
            "skipped": self.skipped,
            "failed": self.failed,
            "warnings": warnings,
            "items": if self.finished.is_some() { self.items.clone() } else { Vec::new() },
            "job": self.json(),
        });
        if !errors.is_empty() {
            body["error"] = errors.join("; ").into();
        }
        body
    }
}

struct Failure {
    status: u16,
    message: String,
}

fn fail(status: u16, message: impl Into<String>) -> Failure {
    Failure { status, message: message.into() }
}

fn failed(err: anyhow::Error) -> Failure {
    fail(500, format!("{err:#}"))
}

struct Reply {
    status: u16,
    body: Body,
}

enum Body {
    Json(Value),
    Html(&'static str),
    Nothing,
}

impl Reply {
    fn json(status: u16, value: Value) -> Reply {
        Reply { status, body: Body::Json(value) }
    }

    fn failed(failure: Failure) -> Reply {
        Reply::json(failure.status, json!({ "error": failure.message }))
    }

    fn into_response(self, origin: &str) -> Response<Cursor<Vec<u8>>> {
        let (bytes, kind) = match self.body {
            Body::Json(value) => (value.to_string().into_bytes(), "application/json; charset=utf-8"),
            Body::Html(page) => (page.as_bytes().to_vec(), "text/html; charset=utf-8"),
            Body::Nothing => (Vec::new(), "text/plain"),
        };
        let mut headers = vec![("content-type", kind.to_string()), ("cache-control", "no-store".to_string())];
        // An extension calls from an origin of its own. Any other origin, a website's, gets no leave to call.
        let extension = ["chrome-extension://", "moz-extension://", "safari-web-extension://"]
            .iter()
            .any(|scheme| origin.starts_with(scheme));
        if origin.is_empty() || extension {
            headers.extend([
                ("access-control-allow-origin", if origin.is_empty() { "*".to_string() } else { origin.to_string() }),
                ("vary", "origin".to_string()),
                ("access-control-allow-headers", "authorization, content-type, x-api-key".to_string()),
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

const WELCOME: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Second Media Brain</title>
<style>
  html, body { margin: 0; height: 100%; background: #121316; color: #ececef; font: 15px/1.5 system-ui, sans-serif; }
  main { height: 100%; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 4px; }
  p { margin: 0; color: #a1a3ab; }
</style></head>
<body><main><strong>Second Media Brain is open on this computer.</strong>
<p>What the extension saves goes into the library on screen. You can close this tab.</p></main></body></html>
"#;

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, io::Write};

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
        let path = |path: &str| Destination { id: None, path: path.into() };
        assert_eq!(path(" design /LOGOS ").resolve(&folders, &mut make).unwrap().folder.as_deref(), Some("l"));
        let deeper = path("Design / Logos / Old / Gone?").resolve(&folders, &mut make).unwrap();
        assert_eq!(deeper.folder.as_deref(), Some("new2"));
        assert_eq!(
            made,
            [folder("new1", "Old", Some("l")), folder("new2", "Gone", Some("new1"))],
            "names are cleaned as the server cleans them"
        );
        let mut make = |name: &str, parent: Option<&str>| anyhow::Ok(folder("other", name, parent));
        assert_eq!(path(" / ").resolve(&folders, &mut make).unwrap().folder, None);

        let by_id = Destination { id: Some("x".into()), path: "Design".into() };
        assert_eq!(by_id.resolve(&folders, &mut make).unwrap().folder.as_deref(), Some("x"));
        let gone = Destination { id: Some("deleted".into()), path: String::new() };
        let resolved = gone.resolve(&folders, &mut make).unwrap();
        assert_eq!((resolved.folder, resolved.warnings.len()), (None, 1));
        let gone_but_named = Destination { id: Some("deleted".into()), path: "Design".into() };
        assert_eq!(gone_but_named.resolve(&folders, &mut make).unwrap().folder.as_deref(), Some("d"));
    }

    #[test]
    fn tags_come_as_lists_json_or_commas() {
        assert_eq!(parse_tags(&json!(["a", " b ", "A"])), ["a", "b"]);
        assert_eq!(parse_tags(&json!("[\"x\", \"y\"]")), ["x", "y"]);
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
        shown: Arc<Mutex<Vec<Tile>>>,
    }

    impl Running {
        fn start() -> Running {
            let library = tempfile::tempdir().unwrap();
            let root = crate::store::create_library(library.path()).unwrap();
            let (asks, mut questions) = unbounded::<Ask>();
            let server = Server::start(0, &library.path().join("token"), asks);
            assert_eq!(server.problem(), None);
            let shown = Arc::new(Mutex::new(Vec::new()));
            let told = shown.clone();
            thread::spawn(move || {
                let store = Store::open(&root);
                let mut folders = Vec::new();
                while let Some(ask) = futures::executor::block_on(questions.next()) {
                    match ask {
                        Ask::Library(answer) => {
                            let snapshot = Snapshot {
                                folders: folders.clone(),
                                tags: vec!["red".into()],
                                appearance: Appearance::default(),
                            };
                            let _ = answer.send(Some(snapshot));
                        }
                        Ask::Prepare(destination, answer) => {
                            let mut made = Vec::new();
                            let resolved = destination.resolve(&folders, |name, parent| {
                                made.push(store.create_folder(name, parent)?);
                                Ok(made[made.len() - 1].clone())
                            });
                            folders.extend(made);
                            let ready = resolved.map_err(|err| err.to_string()).map(|resolved| Ready {
                                root: root.clone(),
                                folder: resolved.folder,
                                known: HashSet::new(),
                                warnings: resolved.warnings,
                            });
                            let _ = answer.send(ready);
                        }
                        Ask::Added { tiles, .. } => told.lock().unwrap().extend(tiles),
                        Ask::Show => {}
                    }
                }
            });
            Running { server, library, shown }
        }

        fn call(&self, method: &str, path: &str, token: Option<&str>, body: Option<(&str, Vec<u8>)>) -> (u16, Value) {
            let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
            let url = format!("{}{path}", self.server.url());
            let authorization = token.map(|token| format!("Bearer {token}"));
            let mut response = match body {
                None => {
                    let mut request = agent.get(&url);
                    if method == "OPTIONS" {
                        return (
                            agent
                                .options(&url)
                                .header("origin", "chrome-extension://abc")
                                .call()
                                .unwrap()
                                .status()
                                .as_u16(),
                            Value::Null,
                        );
                    }
                    if let Some(authorization) = &authorization {
                        request = request.header("authorization", authorization);
                    }
                    request.call().unwrap()
                }
                Some((content_type, bytes)) => {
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

        fn add(&self, body: Value) -> (u16, Value) {
            self.call(
                "POST",
                "/api/add",
                Some(&self.server.token()),
                Some(("application/json", body.to_string().into_bytes())),
            )
        }
    }

    fn png() -> Vec<u8> {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(6, 4, image::Rgba([0, 128, 255, 255]))
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut png))
            .unwrap();
        png
    }

    #[test]
    fn the_extension_must_bring_the_token() {
        let running = Running::start();
        let token = running.server.token();
        assert!(token.starts_with("smb_") && token.len() == 68);
        assert_eq!(running.call("GET", "/api/health", None, None), (200, json!({ "ok": true })));
        assert_eq!(running.call("GET", "/api/autocomplete", None, None).0, 401);
        assert_eq!(running.call("GET", "/api/autocomplete", Some("smb_wrong"), None).0, 401);
        let (status, suggestions) = running.call("GET", "/api/autocomplete", Some(&token), None);
        assert_eq!((status, &suggestions["tags"]), (200, &json!(["red"])));
        let (_, look) = running.call("GET", "/api/settings/appearance", Some(&token), None);
        assert_eq!(look["accent"]["hex"], "#5b8cff");
        assert_eq!(running.call("GET", "/api/items", Some(&token), None).0, 404);
        assert_eq!(running.call("GET", "/api/jobs/nothing", Some(&token), None).0, 404);
        assert_eq!(running.call("OPTIONS", "/api/add", None, None).0, 204);

        running.server.renew_token().unwrap();
        assert_eq!(running.call("GET", "/api/bootstrap", Some(&token), None).0, 401, "the old token stops working");
        assert_eq!(running.call("GET", "/api/bootstrap", Some(&running.server.token()), None).0, 200);
        let kept = fs::read_to_string(running.library.path().join("token")).unwrap();
        assert_eq!(kept, running.server.token(), "the token lasts past a restart");
    }

    #[test]
    fn a_note_and_a_screenshot_become_items_in_the_folder_named() {
        let running = Running::start();
        let (status, answer) =
            running.add(json!({ "text": "\n  Buy milk  \nand bread", "notes": "soon", "tags": ["home", "Home"], "folder": "Lists / Errands" }));
        assert_eq!((status, &answer["created"], &answer["pending"]), (201, &json!(1), &json!(false)), "{answer}");
        assert_eq!(answer["items"][0]["name"], "Buy milk");

        let boundary = "----second-media-brain";
        let mut form = Vec::new();
        for (name, value) in [
            ("name", "Screenshot - A page"),
            ("pageUrl", "https://example.com/page"),
            ("folder", "lists"),
            ("tags", "shots,web"),
            ("source", "web"),
        ] {
            write!(form, "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").unwrap();
        }
        write!(form, "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"screenshot.png\"\r\nContent-Type: image/png\r\n\r\n").unwrap();
        form.extend(png());
        write!(form, "\r\n--{boundary}--\r\n").unwrap();
        let token = running.server.token();
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let (status, answer) = running.call("POST", "/api/add", Some(&token), Some((&content_type, form)));
        assert_eq!(status, 201, "{answer}");

        let catalog = catalog::load(running.library.path(), None).unwrap();
        let lists = catalog.folders.iter().find(|folder| folder.name == "Lists").unwrap();
        let errands = catalog.folders.iter().find(|folder| folder.name == "Errands").unwrap();
        assert_eq!(errands.parent.as_ref(), Some(&lists.id));
        let by_name: HashMap<&str, &Tile> = catalog.tiles.iter().map(|tile| (tile.name.as_str(), tile)).collect();
        let note = by_name["Buy milk"];
        assert_eq!((note.kind.as_str(), note.source.as_str(), note.notes.as_str()), ("bookmark", "api", "soon"));
        assert_eq!((note.tags.clone(), note.folders.clone()), (vec!["home".to_string()], vec![errands.id.clone()]));
        let shot = by_name["Screenshot - A page"];
        assert_eq!((shot.kind.as_str(), shot.width, shot.source.as_str()), ("image", Some(6), "web"));
        assert_eq!((shot.url.as_deref(), shot.media_url.as_deref()), (Some("https://example.com/page"), None));
        assert_eq!(
            (shot.tags.clone(), shot.folders.clone()),
            (vec!["shots".to_string(), "web".to_string()], vec![lists.id.clone()])
        );
        assert_eq!(running.shown.lock().unwrap().len(), 2, "the app shows what was added");

        assert_eq!(running.add(json!({ "url": "ftp://example.com/file" })).0, 400);
        assert_eq!(running.add(json!({})).0, 400);
        assert_eq!(running.add(json!({ "text": "no links", "linksOnly": true })).0, 400);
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

    #[test]
    fn a_picture_from_a_page_is_fetched_with_the_page_as_referer() {
        let pictures = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let site = format!("http://127.0.0.1:{}", pictures.server_addr().to_ip().unwrap().port());
        let referers = Arc::new(Mutex::new(Vec::new()));
        let seen = referers.clone();
        thread::spawn(move || {
            for request in pictures.incoming_requests() {
                seen.lock().unwrap().push(header(&request, "referer").unwrap_or_default().to_string());
                let response = if request.url() == "/big.png" {
                    Response::from_data(b"gone".to_vec()).with_status_code(404)
                } else {
                    Response::from_data(png()).with_header(Header::from_bytes("content-type", "image/png").unwrap())
                };
                let _ = request.respond(response);
            }
        });
        let running = Running::start();
        let body = json!({
            "url": format!("{site}/big.png"),
            "fallbackUrls": [format!("{site}/small.png")],
            "pageUrl": "https://example.com/gallery",
            "name": "A blue box",
            "tags": "blue",
            "async": true,
        });
        let (status, answer) = running.add(body);
        assert_eq!((status, &answer["pending"]), (202, &json!(true)), "{answer}");
        let id = answer["job"]["id"].as_str().unwrap().to_string();
        let token = running.server.token();
        let job = (0..100)
            .find_map(|_| {
                let (_, job) = running.call("GET", &format!("/api/jobs/{id}"), Some(&token), None);
                if job["status"] == "done" {
                    return Some(job);
                }
                thread::sleep(Duration::from_millis(50));
                None
            })
            .expect("the job finishes");
        assert_eq!((&job["imported"], &job["failed"]), (&json!(1), &json!(0)), "{job}");
        assert_eq!(*referers.lock().unwrap(), ["https://example.com/gallery", "https://example.com/gallery"]);
        let shown = running.shown.lock().unwrap();
        let tile = shown.first().expect("the app shows the picture");
        assert_eq!(
            (tile.name.as_str(), tile.kind.as_str(), tile.tags.clone()),
            ("A blue box", "image", vec!["blue".to_string()])
        );
        assert_eq!(tile.url.as_deref(), Some("https://example.com/gallery"));
        assert_eq!(tile.media_url.as_deref(), Some(format!("{site}/small.png").as_str()));
    }
}
