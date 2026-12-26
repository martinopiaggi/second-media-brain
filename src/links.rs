//! Import direct media URLs and X attachments, falling back to FxTwitter when the embed API fails.

use std::{
    collections::{HashSet, VecDeque},
    f64::consts::PI,
    fs,
    io::Read,
    path::PathBuf,
    sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::Duration,
};

use anyhow::{Context, bail};
use regex::Regex;
use serde_json::Value;
use url::Url;

use crate::{
    catalog::Tile,
    store::{Media, NewItem, Store, kind_of},
};

const USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0 Safari/537.36";
/// The most of an API's answer that is read.
const JSON_BYTES: u64 = 2_000_000;
const PICTURE_BYTES: u64 = 100 << 20;
const VIDEO_BYTES: u64 = 1 << 30;
const AT_ONCE: usize = 3;
/// Enough of a file's start to tell its format: an MPEG transport stream repeats its mark after 188 bytes.
const HEAD_BYTES: u64 = 512;
const EMBED_API: &str = "https://cdn.syndication.twimg.com";
const FX_API: &str = "https://api.fxtwitter.com";

static POST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:https?://)?(?:www\.|mobile\.|m\.)?(?:x|twitter|fxtwitter|vxtwitter|fixupx|fixvx|twittpr|nitter)\.(?:com|net|poast\.org)/(?:#!/)?(?:[A-Za-z0-9_]{1,30}|i(?:/web)?)/status(?:es)?/(\d{1,25})",
    )
    .expect("a valid pattern")
});
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s<>"'`]+"#).expect("a valid pattern"));

/// Something in pasted text that may hold media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An X post, by its id: its photos, GIFs and videos.
    Post(String),
    /// The address of a picture or a video.
    Link(String),
}

impl Target {
    pub fn label(&self) -> String {
        match self {
            Target::Post(id) => format!("X post {id}"),
            Target::Link(url) => url.trim_start_matches("https://").trim_start_matches("http://").to_string(),
        }
    }
}

/// Deduplicate pasted targets, keeping X posts ahead of direct links.
pub fn targets(text: &str) -> Vec<Target> {
    let mut targets = Vec::new();
    let mut posts = Vec::new();
    for found in POST.captures_iter(text) {
        let id = found[1].to_string();
        posts.push(bare(&found[0]).to_string());
        if !targets.contains(&Target::Post(id.clone())) {
            targets.push(Target::Post(id));
        }
    }
    for found in LINK.find_iter(text) {
        let url = found.as_str().trim_end_matches([')', ',', '.', ';', '!', '?', ']']).to_string();
        let is_post = posts.iter().any(|post| bare(&url).starts_with(post.as_str()));
        if !is_post && !targets.contains(&Target::Link(url.clone())) {
            targets.push(Target::Link(url));
        }
    }
    targets
}

fn bare(url: &str) -> &str {
    url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url)
}

/// What importing one target came to.
pub struct Done {
    /// Which of the targets it was.
    pub at: usize,
    pub label: String,
    pub added: Vec<Tile>,
    /// Media already in the library, left alone.
    pub skipped: usize,
    /// Why it failed, once for each of a post's attachments that did, beside whatever was added. The label isn't in it.
    pub errors: Vec<String>,
}

/// Where an import goes, and what the person importing added to it.
#[derive(Debug, Default)]
pub struct Import {
    pub root: PathBuf,
    pub folder: Option<String>,
    /// The media addresses already in the library, which are skipped.
    pub known: HashSet<String>,
    pub tags: Vec<String>,
    /// A name for what a lone link brings, instead of the one read from it.
    pub name: Option<String>,
    /// The page the links were found on. It goes as the Referer, since some sites refuse their pictures to anyone
    /// else, and stays as the source of a picture or video taken by its own address.
    pub page: Option<String>,
    /// Other addresses of a lone link's file, best first, tried in turn when it fails.
    pub fallbacks: Vec<String>,
}

/// Imports the targets a few at a time, on threads of its own: a video can take minutes. `deliver` runs once per
/// target, as each finishes; the thread returned ends after the last.
pub fn start(
    targets: Vec<Target>,
    mut import: Import,
    deliver: impl Fn(Done) + Send + Sync + 'static,
) -> std::io::Result<JoinHandle<()>> {
    // With several links there's no telling which one a name or another address stands for.
    if targets.len() != 1 {
        import.name = None;
        import.fallbacks.clear();
    }
    thread::Builder::new().name("import-links".into()).spawn(move || {
        let queue = Mutex::new(targets.into_iter().enumerate().collect::<VecDeque<_>>());
        let store = Store::open(&import.root);
        let claims = Claims::new(std::mem::take(&mut import.known));
        let importer =
            Importer { agent: agent(), store, claims, import, embed_api: EMBED_API.into(), fx_api: FX_API.into() };
        // A call of its own, so the queue is unlocked again before the download starts.
        let next = || queue.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
        thread::scope(|scope| {
            for _ in 0..AT_ONCE {
                scope.spawn(|| {
                    while let Some((at, target)) = next() {
                        deliver(importer.import(at, &target));
                    }
                });
            }
        });
    })
}

/// The media addresses this import leaves alone: those in the library, and those another of its threads is fetching.
struct Claims {
    addresses: Mutex<Addresses>,
    settled: Condvar,
}

struct Addresses {
    known: HashSet<String>,
    fetching: HashSet<String>,
}

/// The right to fetch one address. Dropping it lets the address be tried again, unless it was kept.
struct Claim<'a> {
    claims: &'a Claims,
    url: String,
}

impl Claims {
    fn new(known: HashSet<String>) -> Self {
        Self { addresses: Mutex::new(Addresses { known, fetching: HashSet::new() }), settled: Condvar::new() }
    }

    fn lock(&self) -> MutexGuard<'_, Addresses> {
        self.addresses.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// None when the library has the address. One being fetched is waited for, since that can still fail. A thread
    /// holds one claim at a time, so two never wait for each other.
    fn claim(&self, url: &str) -> Option<Claim<'_>> {
        let mut addresses = self
            .settled
            .wait_while(self.lock(), |addresses| addresses.fetching.contains(url))
            .unwrap_or_else(PoisonError::into_inner);
        if addresses.known.contains(url) {
            return None;
        }
        addresses.fetching.insert(url.to_string());
        Some(Claim { claims: self, url: url.to_string() })
    }
}

impl Claim<'_> {
    /// The library has it now.
    fn keep(self) {
        self.claims.lock().known.insert(self.url.clone());
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.claims.lock().fetching.remove(&self.url);
        self.claims.settled.notify_all();
    }
}

struct Importer {
    agent: ureq::Agent,
    store: Store,
    claims: Claims,
    import: Import,
    embed_api: String,
    fx_api: String,
}

impl Importer {
    fn import(&self, at: usize, target: &Target) -> Done {
        let mut done = Done { at, label: target.label(), added: Vec::new(), skipped: 0, errors: Vec::new() };
        let found = match target {
            Target::Post(id) => self.post(id, &mut done),
            Target::Link(url) => self.link(url, &mut done),
        };
        if let Err(err) = found {
            done.errors.push(format!("{err:#}"));
        }
        done
    }

    fn add(&self, item: NewItem, done: &mut Done) -> anyhow::Result<()> {
        let item = NewItem { tags: self.import.tags.clone(), ..item };
        match self.store.add(item, self.import.folder.as_deref())? {
            Some(tile) => done.added.push(tile),
            None => done.skipped += 1,
        }
        Ok(())
    }

    /// The name given for what the link brings, else the one it came with.
    fn named(&self, found: String) -> String {
        self.import.name.clone().unwrap_or(found)
    }

    /// A post's photos, GIFs and videos, one item each. One that fails doesn't keep the others out.
    fn post(&self, id: &str, done: &mut Done) -> anyhow::Result<()> {
        let post = self.fetch_post(id)?;
        if post.media.is_empty() {
            bail!("the post has no pictures or videos");
        }
        let count = post.media.len();
        for (at, media) in post.media.iter().enumerate() {
            if let Err(err) = self.attachment(&post, at, media, done) {
                let which = if count > 1 { format!("{} of {count}: ", at + 1) } else { String::new() };
                done.errors.push(format!("{which}{err:#}"));
            }
        }
        Ok(())
    }

    fn attachment(&self, post: &Post, at: usize, media: &Attachment, done: &mut Done) -> anyhow::Result<()> {
        let url = media.url.as_deref().context("X gave no address for this picture or video")?;
        let Some(claim) = self.claims.claim(url) else {
            done.skipped += 1;
            return Ok(());
        };
        let title = self.named(post.title());
        let base = NewItem {
            name: if post.media.len() > 1 { format!("{title} ({})", at + 1) } else { title },
            source: "x",
            url: Some(post.url.clone()),
            media_url: Some(url.to_string()),
            author: post.author.clone(),
            author_handle: post.handle.clone(),
            author_avatar: post.avatar.clone(),
            text: Some(post.text.clone()).filter(|text| !text.is_empty()),
            posted: post.posted,
            width: media.width,
            height: media.height,
            ..NewItem::default()
        };
        let new = match media.kind {
            Attached::Photo => {
                let photo = |url: &str| {
                    let mut response = self.get(url, "*/*")?;
                    anyhow::Ok((read_picture(&mut response)?, content_type(&response)))
                };
                let (bytes, mime) = photo(url).or_else(|err| media.fallback.as_deref().map_or(Err(err), photo))?;
                let ext = ext_from_mime(&mime).unwrap_or("jpg").to_string();
                NewItem { media: Some(Media::Bytes(bytes)), ext, mime: Some(mime), ..base }
            }
            Attached::Gif | Attached::Video => NewItem {
                kind: Some(if media.kind == Attached::Gif { "gif" } else { "video" }),
                media: Some(Media::Download(self.save_video(self.get(url, "video/*,*/*")?, url)?)),
                ext: "mp4".into(),
                mime: Some("video/mp4".into()),
                duration: media.duration,
                ..base
            },
        };
        self.add(new, done)?;
        claim.keep();
        Ok(())
    }

    fn fetch_post(&self, id: &str) -> anyhow::Result<Post> {
        let embed = format!("{}/tweet-result?id={id}&lang=en&token={}", self.embed_api, syndication_token(id));
        let mut incomplete = None;
        let first = match self.json(&embed) {
            Ok(json) if json["id_str"].is_string() && json["__typename"] != "TweetTombstone" => {
                match Post::from_embed(&json) {
                    Some(post) if post.complete() => return Ok(post),
                    post => incomplete = post.filter(|post| !post.media.is_empty()),
                }
                "unavailable".to_string()
            }
            Ok(_) => "unavailable".to_string(),
            Err(err) => format!("{err:#}"),
        };
        let second = match self.json(&format!("{}/status/{id}", self.fx_api)) {
            Ok(json) => match Post::from_fx(&json["tweet"]) {
                Some(post) if post.complete() || incomplete.is_none() => return Ok(post),
                _ => json["message"].as_str().unwrap_or("no data").to_string(),
            },
            Err(err) => format!("{err:#}"),
        };
        // What the embed API did give is still worth having: the rest is reported as failed.
        incomplete.with_context(|| format!("couldn't read the post (embed: {first}; fxtwitter: {second})"))
    }

    /// A picture or a video by its address, or by the first of the other addresses that works. What the library
    /// refuses is final: another size of the same picture mustn't get in instead.
    fn link(&self, url: &str, done: &mut Done) -> anyhow::Result<()> {
        // The first address's failure is the one to report: the others only stand in for it.
        let mut failure = None;
        for url in std::iter::once(url).chain(self.import.fallbacks.iter().map(String::as_str)) {
            let Some(claim) = self.claims.claim(url) else {
                done.skipped += 1;
                return Ok(());
            };
            match self.fetch_link(url) {
                Ok(item) => {
                    self.add(item, done)?;
                    claim.keep();
                    return Ok(());
                }
                Err(err) => failure = failure.or(Some(err)),
            }
        }
        failure.map_or(Ok(()), Err)
    }

    /// Downloads a picture or a video. Anything else, a page above all, is refused.
    fn fetch_link(&self, url: &str) -> anyhow::Result<NewItem> {
        if Url::parse(url).is_err() {
            bail!("not a web address");
        }
        let referer = self.import.page.as_deref();
        let mut response = self.request(url, "image/*,video/*", referer)?;
        let mime = content_type(&response);
        let ext = download_extension(url, &mime);
        let stem = name_from_url(url);
        let base = NewItem {
            name: self.named(stem.clone()),
            original_stem: Some(stem),
            source: "web",
            url: Some(referer.unwrap_or(url).to_string()),
            media_url: Some(url.to_string()),
            ..NewItem::default()
        };
        if mime.starts_with("image/") {
            let bytes = read_picture(&mut response)?;
            return Ok(NewItem { media: Some(Media::Bytes(bytes)), ext, mime: Some(mime), ..base });
        }
        if mime.starts_with("video/") || (!mime.contains("html") && kind_of(&ext.to_ascii_lowercase()) == "video") {
            let file = self.save_video(response, url)?;
            let ext = if ext.is_empty() { "mp4".to_string() } else { ext };
            let mime = if mime.is_empty() { "video/mp4".to_string() } else { mime };
            return Ok(NewItem {
                kind: Some("video"),
                media: Some(Media::Download(file)),
                ext,
                mime: Some(mime),
                ..base
            });
        }
        bail!("not a picture or a video ({})", if mime.is_empty() { "unknown type" } else { &mime })
    }

    fn get(&self, url: &str, accept: &str) -> anyhow::Result<ureq::http::Response<ureq::Body>> {
        self.request(url, accept, None)
    }

    fn request(
        &self,
        url: &str,
        accept: &str,
        referer: Option<&str>,
    ) -> anyhow::Result<ureq::http::Response<ureq::Body>> {
        let mut request = self.agent.get(url).header("accept", accept);
        if let Some(referer) = referer {
            request = request.header("referer", referer);
        }
        let response = request.call().with_context(|| format!("fetching {url}"))?;
        if response.status().as_u16() == 206 {
            bail!("only part of the file was returned by {url}");
        }
        if !response.status().is_success() {
            bail!("HTTP {} from {url}", response.status().as_u16());
        }
        Ok(response)
    }

    fn json(&self, url: &str) -> anyhow::Result<Value> {
        let mut response = self.get(url, "application/json")?;
        let bytes = read_limited(&mut response, JSON_BYTES)?;
        serde_json::from_slice(&bytes).with_context(|| format!("reading the answer from {url}"))
    }

    /// Streams the answer into a file beside the library's media, from where adding it moves it into place. Its first
    /// bytes must be a video's, whatever type the server gave it: an expired link can answer with a page.
    fn save_video(
        &self,
        mut response: ureq::http::Response<ureq::Body>,
        url: &str,
    ) -> anyhow::Result<tempfile::NamedTempFile> {
        let mut body = response.body_mut().as_reader().take(VIDEO_BYTES + 1);
        let mut head = Vec::new();
        body.by_ref().take(HEAD_BYTES).read_to_end(&mut head).with_context(|| format!("downloading {url}"))?;
        if !is_video(&head) {
            bail!("the file isn't a video, whatever {url} says");
        }
        let dir = self.store.root().join("files");
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        let copied =
            std::io::copy(&mut head.as_slice().chain(body), &mut file).with_context(|| format!("downloading {url}"))?;
        if copied > VIDEO_BYTES {
            bail!("the video is larger than {} MB", VIDEO_BYTES >> 20);
        }
        Ok(file)
    }
}

/// Whether a file that starts with these bytes is a video, of the formats that are met on the web.
pub(crate) fn is_video(head: &[u8]) -> bool {
    let starts = |mark: &[u8]| head.starts_with(mark);
    let at = |at: usize, mark: &[u8]| head.get(at..at + mark.len()) == Some(mark);
    // MP4 and MOV; before `ftyp` was thought of, a MOV started with any of the others.
    [b"ftyp", b"moov", b"mdat", b"wide", b"free", b"skip"].iter().any(|mark| at(4, *mark))
        || starts(b"\x1a\x45\xdf\xa3") // WebM and MKV
        || (starts(b"RIFF") && at(8, b"AVI "))
        || starts(b"OggS")
        || starts(b"FLV\x01")
        || starts(b"\x30\x26\xb2\x75\x8e\x66\xcf\x11") // WMV
        || starts(b"\x00\x00\x01\xba") // MPEG
        || starts(b"\x00\x00\x01\xb3")
        || (starts(b"G") && at(188, b"G")) // MPEG transport stream
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .build()
        .into()
}

fn content_type(response: &ureq::http::Response<ureq::Body>) -> String {
    response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .unwrap_or_default()
}

fn read_limited(response: &mut ureq::http::Response<ureq::Body>, limit: u64) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    response.body_mut().as_reader().take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        bail!("larger than {} MB", limit >> 20);
    }
    Ok(bytes)
}

pub(crate) fn is_picture(bytes: &[u8]) -> bool {
    image::guess_format(bytes).is_ok()
        || (bytes.get(4..8) == Some(b"ftyp")
            && matches!(
                bytes.get(8..12),
                Some(b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1" | b"avif" | b"avis")
            ))
}

/// The whole picture, refused when the bytes aren't one, whatever type the server gave them.
fn read_picture(response: &mut ureq::http::Response<ureq::Body>) -> anyhow::Result<Vec<u8>> {
    let bytes = read_limited(response, PICTURE_BYTES)?;
    if !is_picture(&bytes) {
        bail!("the file isn't a picture, whatever its address says");
    }
    Ok(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attached {
    Photo,
    Gif,
    Video,
}

#[derive(Debug)]
struct Attachment {
    kind: Attached,
    /// None when X lists it without an address that can be downloaded.
    url: Option<String>,
    /// A photo's address at its usual size, for when the original won't come.
    fallback: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    duration: Option<f64>,
}

impl Attachment {
    fn photo(url: Option<&str>, width: Option<u32>, height: Option<u32>) -> Self {
        Self {
            kind: Attached::Photo,
            url: url.map(original_photo),
            fallback: url.map(str::to_owned),
            width,
            height,
            duration: None,
        }
    }
}

#[derive(Debug)]
struct Post {
    id: String,
    url: String,
    text: String,
    posted: Option<i64>,
    author: Option<String>,
    handle: Option<String>,
    avatar: Option<String>,
    media: Vec<Attachment>,
}

impl Post {
    fn from_embed(json: &Value) -> Option<Post> {
        let id = json["id_str"].as_str()?.to_string();
        let mut text = json["text"].as_str().unwrap_or("").to_string();
        for link in json["entities"]["urls"].as_array().into_iter().flatten() {
            if let (Some(short), Some(long)) = (link["url"].as_str(), link["expanded_url"].as_str()) {
                text = text.replace(short, long);
            }
        }
        for media in json["entities"]["media"].as_array().into_iter().flatten() {
            if let Some(short) = media["url"].as_str() {
                text = text.replace(short, "");
            }
        }
        let details = match json["mediaDetails"].as_array() {
            Some(details) if !details.is_empty() => details,
            _ => json["quoted_tweet"]["mediaDetails"].as_array().map(Vec::as_slice).unwrap_or_default(),
        };
        let media = details
            .iter()
            .map(|media| {
                let width = number(&media["original_info"]["width"]);
                let height = number(&media["original_info"]["height"]);
                if media["type"] == "photo" {
                    return Attachment::photo(media["media_url_https"].as_str(), width, height);
                }
                Attachment {
                    kind: if media["type"] == "animated_gif" { Attached::Gif } else { Attached::Video },
                    url: media["video_info"]["variants"].as_array().and_then(|variants| best_mp4(variants)),
                    fallback: None,
                    width,
                    height,
                    duration: media["video_info"]["duration_millis"].as_f64().map(|millis| millis / 1000.),
                }
            })
            .collect();
        let handle = json["user"]["screen_name"].as_str().map(str::to_string);
        Some(Post {
            url: format!("https://x.com/{}/status/{id}", handle.as_deref().unwrap_or("i")),
            id,
            text: decode_entities(&text).trim().to_string(),
            posted: json["created_at"].as_str().and_then(second_media_brain_core::Millis::parse).map(|millis| millis.0),
            author: json["user"]["name"].as_str().map(str::to_string),
            avatar: json["user"]["profile_image_url_https"].as_str().map(|url| url.replace("_normal.", "_bigger.")),
            handle,
            media,
        })
    }

    fn from_fx(tweet: &Value) -> Option<Post> {
        let id = match &tweet["id"] {
            Value::String(id) => id.clone(),
            Value::Number(id) => id.to_string(),
            _ => return None,
        };
        let all = match tweet["media"]["all"].as_array() {
            Some(all) if !all.is_empty() => all,
            _ => tweet["quote"]["media"]["all"].as_array().map(Vec::as_slice).unwrap_or_default(),
        };
        let media = all
            .iter()
            .map(|media| {
                let url = media["url"].as_str();
                let (width, height) = (number(&media["width"]), number(&media["height"]));
                if media["type"] == "photo" {
                    return Attachment::photo(url, width, height);
                }
                Attachment {
                    kind: if media["type"] == "gif" { Attached::Gif } else { Attached::Video },
                    url: url.map(str::to_owned),
                    fallback: None,
                    width,
                    height,
                    duration: media["duration"].as_f64().filter(|seconds| *seconds > 0.),
                }
            })
            .collect();
        let handle = tweet["author"]["screen_name"].as_str().map(str::to_string);
        Some(Post {
            url: tweet["url"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("https://x.com/{}/status/{id}", handle.as_deref().unwrap_or("i"))),
            id,
            text: decode_entities(tweet["text"].as_str().unwrap_or("")).trim().to_string(),
            posted: tweet["created_timestamp"].as_i64().map(|seconds| seconds * 1000),
            author: tweet["author"]["name"].as_str().map(str::to_string),
            avatar: tweet["author"]["avatar_url"].as_str().map(str::to_string),
            handle,
            media,
        })
    }

    /// Whether it has media, all of it with an address.
    fn complete(&self) -> bool {
        !self.media.is_empty() && self.media.iter().all(|media| media.url.is_some())
    }

    /// The text without its links, shortened; a post without words is named after its author.
    fn title(&self) -> String {
        let words: Vec<&str> = self.text.split_whitespace().filter(|word| !word.starts_with("http")).collect();
        let clean = words.join(" ");
        if clean.is_empty() {
            return format!("@{} \u{00b7} {}", self.handle.as_deref().unwrap_or("x"), self.id);
        }
        if clean.chars().count() > 90 {
            return format!("{}\u{2026}", clean.chars().take(88).collect::<String>().trim_end());
        }
        clean
    }
}

fn number(value: &Value) -> Option<u32> {
    value.as_u64().and_then(|number| u32::try_from(number).ok())
}

fn best_mp4(variants: &[Value]) -> Option<String> {
    variants
        .iter()
        .filter(|variant| variant["content_type"] == "video/mp4" || variant["type"] == "video/mp4")
        .max_by_key(|variant| variant["bitrate"].as_u64().unwrap_or(0))
        .and_then(|variant| variant["url"].as_str().or(variant["src"].as_str()))
        .map(str::to_string)
}

/// `pbs.twimg.com/media/ABC.jpg` at its original size: `pbs.twimg.com/media/ABC?format=jpg&name=orig`.
fn original_photo(url: &str) -> String {
    static PHOTO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(https://pbs\.twimg\.com/media/[^.?]+)\.(jpe?g|png|webp)").expect("a valid pattern")
    });
    match PHOTO.captures(url) {
        Some(found) => format!("{}?format={}&name=orig", &found[1], found[2].to_lowercase()),
        None => url.to_string(),
    }
}

/// The token X's embed API asks for: the post's id over 10^15, times pi, written in base 36 the way JavaScript
/// writes numbers, without its zeros and point.
fn syndication_token(id: &str) -> String {
    let id: f64 = id.parse().unwrap_or(0.);
    base36(id / 1e15 * PI).replace(['0', '.'], "")
}

/// A positive number in base 36, digit for digit as JavaScript's `toString(36)` writes it (V8's
/// DoubleToRadixCString): as many fractional digits as tell the number apart from its neighbours, rounded to even.
fn base36(value: f64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let digit_of = |c: u8| if c > b'9' { (c - b'a' + 10) as usize } else { (c - b'0') as usize };
    let mut integer = value.floor();
    let mut fraction = value - integer;
    let mut delta = (0.5 * (value.next_up() - value)).max(0f64.next_up());
    let mut fractional = Vec::new();
    if fraction >= delta {
        loop {
            fraction *= 36.;
            delta *= 36.;
            let digit = fraction as usize;
            fractional.push(DIGITS[digit]);
            fraction -= digit as f64;
            if (fraction > 0.5 || (fraction == 0.5 && digit & 1 == 1)) && fraction + delta > 1. {
                loop {
                    match fractional.pop() {
                        None => {
                            integer += 1.;
                            break;
                        }
                        Some(last) if digit_of(last) + 1 < 36 => {
                            fractional.push(DIGITS[digit_of(last) + 1]);
                            break;
                        }
                        Some(_) => {}
                    }
                }
                break;
            }
            if fraction < delta {
                break;
            }
        }
    }
    let mut whole = Vec::new();
    while integer / 36. >= 2f64.powi(53) {
        integer /= 36.;
        whole.push(b'0');
    }
    loop {
        let remainder = integer % 36.;
        whole.push(DIGITS[remainder as usize]);
        integer = (integer - remainder) / 36.;
        if integer <= 0. {
            break;
        }
    }
    whole.reverse();
    let mut out = String::from_utf8_lossy(&whole).into_owned();
    if !fractional.is_empty() {
        out.push('.');
        out.push_str(&String::from_utf8_lossy(&fractional));
    }
    out
}

fn decode_entities(text: &str) -> String {
    static ENTITY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)&(amp|lt|gt|quot|#39|apos|#\d+|#x[0-9a-f]+);").expect("a valid pattern"));
    ENTITY
        .replace_all(text, |found: &regex::Captures| {
            let name = found[1].to_ascii_lowercase();
            let decoded = match name.as_str() {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "#39" | "apos" => Some('\''),
                hex if hex.starts_with("#x") => u32::from_str_radix(&hex[2..], 16).ok().and_then(char::from_u32),
                decimal => decimal[1..].parse().ok().and_then(char::from_u32),
            };
            decoded.map_or_else(|| found[0].to_string(), String::from)
        })
        .into_owned()
}

/// The last part of the address, without its extension, or else the site's name.
fn name_from_url(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else { return "download".into() };
    let host = parsed.host_str().unwrap_or("download").to_string();
    let last = parsed.path_segments().and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()));
    let decoded = last.map(|last| percent_encoding::percent_decode_str(last).decode_utf8_lossy().into_owned());
    match decoded {
        Some(name) => {
            static EXTENSION: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"(?i)\.[a-z0-9]{2,5}$").expect("a valid pattern"));
            let stem = EXTENSION.replace(&name, "").into_owned();
            if stem.is_empty() { host } else { stem }
        }
        None => host,
    }
}

fn download_extension(url: &str, mime: &str) -> String {
    let parsed = Url::parse(url).ok();
    let ext = parsed
        .as_ref()
        .and_then(|url| url.path().rsplit_once('.'))
        .map(|(_, ext)| ext)
        .filter(|ext| (2..=5).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or_default();
    if let Some(expected) = ext_from_mime(mime) {
        let lower = ext.to_ascii_lowercase();
        if lower != expected && !matches!((expected, lower.as_str()), ("jpg", "jpeg") | ("tiff", "tif")) {
            return expected.into();
        }
    }
    ext.into()
}

pub fn ext_from_mime(mime: &str) -> Option<&'static str> {
    Some(match mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/svg+xml" => "svg",
        "image/heic" => "heic",
        "image/tiff" => "tiff",
        "image/bmp" => "bmp",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::{io::Write, sync::Arc};

    use tiny_http::{Header, Response};

    use super::*;
    use crate::catalog;

    const MP4: &[u8] = include_bytes!("../tests/fixtures/red.mp4");
    const PAGE: &[u8] = b"<html>expired</html>";

    type Answer = (u16, &'static str, Vec<u8>);

    /// A website on a free port, which can answer several requests at once, and the paths asked of it so far. The
    /// answer depends on the path and on how many times it was asked before.
    fn site(answer: impl Fn(&str, usize) -> Answer + Send + Sync + 'static) -> (String, Arc<Mutex<Vec<String>>>) {
        let http = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let site = format!("http://127.0.0.1:{}", http.server_addr().to_ip().unwrap().port());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (seen, answer) = (asked.clone(), Arc::new(answer));
        thread::spawn(move || {
            for request in http.incoming_requests() {
                let path = request.url().split('?').next().unwrap().to_string();
                let before = {
                    let mut seen = seen.lock().unwrap();
                    seen.push(path.clone());
                    seen.iter().filter(|have| **have == path).count() - 1
                };
                let answer = answer.clone();
                thread::spawn(move || {
                    let (status, kind, body) = answer(&path, before);
                    let response = Response::from_data(body)
                        .with_status_code(status)
                        .with_header(Header::from_bytes("content-type", kind).unwrap());
                    let _ = request.respond(response);
                });
            }
        });
        (site, asked)
    }

    fn png(shade: u8) -> Vec<u8> {
        let mut png = Vec::new();
        image::RgbImage::from_pixel(6, 4, image::Rgb([shade, 0, 0]))
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut png))
            .unwrap();
        png
    }

    fn library() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        crate::store::create_library(dir.path()).unwrap();
        dir
    }

    /// Imports the addresses as a paste does. The results come in the order they were done.
    fn import(library: &tempfile::TempDir, urls: &[String], import: Import) -> Vec<Done> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let targets = urls.iter().cloned().map(Target::Link).collect();
        let import = Import { root: library.path().to_path_buf(), ..import };
        start(targets, import, move |done| sender.send(done).unwrap()).unwrap().join().unwrap();
        receiver.iter().collect()
    }

    /// An importer whose X is the site.
    fn importer(library: &tempfile::TempDir, site: &str) -> Importer {
        Importer {
            agent: agent(),
            store: Store::open(library.path()),
            claims: Claims::new(HashSet::new()),
            import: Import::default(),
            embed_api: format!("{site}/embed"),
            fx_api: format!("{site}/fx"),
        }
    }

    fn files(library: &tempfile::TempDir) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(library.path().join("files"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_video_is_saved_from_the_one_answer_that_was_checked() {
        let (site, asked) = site(|_, before| match before {
            0 => (200, "video/mp4", MP4.to_vec()),
            _ => (200, "text/html", PAGE.to_vec()),
        });
        let library = library();
        let done = import(&library, &[format!("{site}/sample.mp4")], Import::default()).remove(0);
        assert_eq!((done.added.len(), done.errors), (1, vec![]));
        assert_eq!(*asked.lock().unwrap(), ["/sample.mp4"]);
        assert_eq!(done.added[0].kind, "video");
        assert_eq!(fs::read(library.path().join("files/sample.mp4")).unwrap(), MP4);
    }

    #[test]
    fn a_page_sent_as_a_video_or_a_picture_leaves_nothing_behind() {
        let (site, _) = site(|path, _| match path {
            "/video.mp4" => (200, "video/mp4", PAGE.to_vec()),
            "/untyped.mp4" => (200, "application/octet-stream", PAGE.to_vec()),
            "/empty.mp4" => (200, "video/mp4", Vec::new()),
            _ => (200, "image/png", PAGE.to_vec()),
        });
        let library = library();
        let urls = ["video.mp4", "untyped.mp4", "empty.mp4", "picture.png"].map(|name| format!("{site}/{name}"));
        let mut done = import(&library, &urls, Import::default());
        done.sort_by_key(|done| done.at);
        for (done, kind) in done.iter().zip(["a video", "a video", "a video", "a picture"]) {
            assert_eq!((done.added.len(), done.skipped, done.errors.len()), (0, 0, 1), "{}", done.label);
            assert!(done.errors[0].contains(&format!("isn't {kind}")), "{:?}", done.errors);
        }
        assert!(files(&library).is_empty());
        assert!(catalog::load(library.path(), None).unwrap().tiles.is_empty());
    }

    #[test]
    fn a_partial_response_is_not_a_complete_video_even_if_the_header_is_valid() {
        let (site, _) = site(|_, _| (206, "video/mp4", MP4[..512].to_vec()));
        let library = library();
        let done = import(&library, &[format!("{site}/partial.mp4")], Import::default()).remove(0);
        assert!(done.errors[0].contains("only part"));
        assert!(files(&library).is_empty());
    }

    #[test]
    fn a_video_cut_short_is_a_failure() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/cut.mp4", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let length = MP4.len();
            write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: video/mp4\r\ncontent-length: {length}\r\n\r\n").unwrap();
            stream.write_all(&MP4[..length - 100]).unwrap();
        });
        let library = library();
        let done = import(&library, &[url], Import::default()).remove(0);
        assert_eq!((done.added.len(), done.errors.len()), (0, 1));
        assert!(files(&library).is_empty());
    }

    #[test]
    fn video_formats_are_told_by_their_first_bytes() {
        let mut stream = vec![0; 200];
        (stream[0], stream[188]) = (b'G', b'G');
        let videos: [&[u8]; 6] =
            [MP4, b"\0\0\0\x08wide\0\0", b"\x1a\x45\xdf\xa3\x01", b"RIFF\0\0\0\0AVI LIST", b"OggS\0", &stream];
        assert!(videos.iter().all(|head| is_video(head)));
        let others: [&[u8]; 6] = [b"", b"ftyp", PAGE, b"#EXTM3U\n", b"{\"error\":1}", b"RIFF\0\0\0\0WEBPVP8 "];
        assert!(others.iter().all(|head| !is_video(head)));
    }

    #[test]
    fn a_slow_link_does_not_hold_up_the_others() {
        let (release, released) = std::sync::mpsc::channel();
        let (release, released) = (Mutex::new(release), Mutex::new(released));
        let (site, _) = site(move |path, _| {
            if path == "/slow.png" {
                // Answered only once the fast one has been asked for.
                let waited = released.lock().unwrap().recv_timeout(Duration::from_secs(5));
                return (if waited.is_ok() { 200 } else { 504 }, "image/png", png(1));
            }
            release.lock().unwrap().send(()).unwrap();
            (200, "image/png", png(2))
        });
        let done = import(&library(), &[format!("{site}/slow.png"), format!("{site}/fast.png")], Import::default());
        assert!(done.iter().all(|done| done.errors.is_empty() && done.added.len() == 1));
    }

    #[test]
    fn a_repeated_link_waits_for_the_first_and_stands_in_when_it_fails() {
        let slow = Duration::from_millis(200);
        let (site, asked) = site(move |path, before| {
            thread::sleep(slow);
            let status = if path == "/flaky.png" && before == 0 { 500 } else { 200 };
            (status, "image/png", png(1))
        });
        let good = format!("{site}/good.png");
        let done = import(&library(), &[good.clone(), good], Import::default());
        let count = |done: &[Done]| {
            let sum = |of: fn(&Done) -> usize| done.iter().map(of).sum::<usize>();
            (sum(|done| done.added.len()), sum(|done| done.skipped), sum(|done| done.errors.len()))
        };
        assert_eq!(count(&done), (1, 1, 0));
        assert_eq!(*asked.lock().unwrap(), ["/good.png"], "downloaded once");

        let flaky = format!("{site}/flaky.png");
        let done = import(&library(), &[flaky.clone(), flaky.clone(), flaky], Import::default());
        assert_eq!(count(&done), (1, 1, 1), "a failure isn't media the library has");
    }

    #[test]
    fn a_failed_link_repeated_among_its_fallbacks_is_still_a_failure() {
        let (site, _) = site(|_, _| (404, "text/plain", Vec::new()));
        let url = format!("{site}/gone.png");
        let fallbacks = vec![url.clone()];
        let done = import(&library(), &[url], Import { fallbacks, ..Import::default() }).remove(0);
        assert_eq!((done.added.len(), done.skipped, done.errors.len()), (0, 0, 1));
    }

    #[test]
    fn what_the_library_refuses_is_not_replaced_by_a_fallback() {
        let (site, asked) = site(|_, _| (200, "image/png", png(1)));
        let library = library();
        // Metadata can't be written, so nothing can be added.
        fs::remove_dir_all(library.path().join("metadata")).unwrap();
        fs::write(library.path().join("metadata"), b"").unwrap();
        let fallbacks = vec![format!("{site}/small.png")];
        let done = import(&library, &[format!("{site}/big.png")], Import { fallbacks, ..Import::default() }).remove(0);
        assert_eq!((done.added.len(), done.errors.len()), (0, 1));
        assert_eq!(*asked.lock().unwrap(), ["/big.png"]);
    }

    /// What X's embed API says of a post with these attachments: videos by their address, or none, and photos.
    fn embed(media: &[(&str, Option<String>)]) -> Vec<u8> {
        let details: Vec<Value> = media
            .iter()
            .map(|(kind, url)| match *kind {
                "photo" => serde_json::json!({ "type": "photo", "media_url_https": url }),
                kind => {
                    let variant = url.iter().map(|url| serde_json::json!({ "content_type": "video/mp4", "url": url }));
                    serde_json::json!({ "type": kind, "video_info": { "variants": variant.collect::<Vec<_>>() } })
                }
            })
            .collect();
        serde_json::json!({ "id_str": "7", "text": "Post", "mediaDetails": details }).to_string().into_bytes()
    }

    #[test]
    fn a_post_brings_what_it_can_and_reports_every_attachment_that_failed() {
        let address = Arc::new(Mutex::new(String::new()));
        let host = address.clone();
        let (site, asked) = site(move |path, _| {
            let media = |name: &str| Some(format!("{}/{name}", host.lock().unwrap()));
            match path {
                "/embed/tweet-result" => {
                    let media = [
                        ("video", media("page.mp4")),
                        ("photo", media("gone.jpg")),
                        ("photo", media("page.jpg")),
                        ("video", None),
                        ("photo", media("good.png")),
                        ("animated_gif", media("good.mp4")),
                    ];
                    (200, "application/json", embed(&media))
                }
                "/good.png" => (200, "image/png", png(1)),
                "/good.mp4" => (200, "video/mp4", MP4.to_vec()),
                "/page.mp4" => (200, "video/mp4", PAGE.to_vec()),
                "/page.jpg" => (200, "text/html", PAGE.to_vec()),
                _ => (404, "text/plain", Vec::new()),
            }
        });
        *address.lock().unwrap() = site.clone();
        let library = library();
        let importer = importer(&library, &site);
        let done = importer.import(0, &Target::Post("7".into()));
        let added: Vec<_> = done.added.iter().map(|tile| (tile.name.as_str(), tile.kind.as_str())).collect();
        assert_eq!(added, [("Post (5)", "image"), ("Post (6)", "gif")]);
        let which: Vec<_> = done.errors.iter().map(|err| err.split(':').next().unwrap()).collect();
        assert_eq!(which, ["1 of 6", "2 of 6", "3 of 6", "4 of 6"], "{:?}", done.errors);
        assert_eq!(files(&library).len(), 2);
        assert_eq!(asked.lock().unwrap().iter().filter(|path| *path == "/good.mp4").count(), 1);

        let again = importer.import(0, &Target::Post("7".into()));
        assert_eq!((again.added.len(), again.skipped, again.errors.len()), (0, 2, 4), "only the failures are retried");
    }

    #[test]
    fn media_the_embed_api_leaves_out_come_from_fxtwitter() {
        let address = Arc::new(Mutex::new(String::new()));
        let host = address.clone();
        let (site, _) = site(move |path, _| match path {
            "/embed/tweet-result" => (200, "application/json", embed(&[("video", None)])),
            "/fx/status/7" => {
                let url = format!("{}/good.mp4", host.lock().unwrap());
                let media = serde_json::json!({ "all": [{ "type": "video", "url": url }] });
                let tweet = serde_json::json!({ "tweet": { "id": "7", "text": "Post", "media": media } });
                (200, "application/json", tweet.to_string().into_bytes())
            }
            _ => (200, "video/mp4", MP4.to_vec()),
        });
        *address.lock().unwrap() = site.clone();
        let library = library();
        let done = importer(&library, &site).import(0, &Target::Post("7".into()));
        assert_eq!((done.added.len(), done.errors), (1, vec![]));
    }

    #[test]
    fn a_paste_becomes_posts_then_links_each_once() {
        let text = "look https://x.com/someone/status/123456789?s=20 and twitter.com/a/status/123456789 \
                    (https://example.com/page), https://example.com/page. https://fxtwitter.com/b/status/42";
        assert_eq!(
            targets(text),
            [
                Target::Post("123456789".into()),
                Target::Post("42".into()),
                Target::Link("https://example.com/page".into()),
            ]
        );
        assert!(targets("no links here").is_empty());
    }

    #[test]
    fn numbers_are_written_in_base_36_as_javascript_writes_them() {
        // expected values come from node: (value).toString(36)
        let cases = [
            (0.5, "0.i"),
            (1. / 3., "0.c"),
            (123.456, "3f.gez4w97ry"),
            (3878.5, "2zq.i"),
            (1e-7, "0.000061oezo085tl"),
            (35.99999999999999, "z.zzzzzzzzz"),
            (9007199254740994., "2gosa7pa2gy"),
            (1e21 / 7., "u5d0mqc966o00"),
        ];
        for (value, expected) in cases {
            assert_eq!(base36(value), expected, "{value}");
        }
        assert_eq!(syndication_token("1729000000000000000"), "46vtajw9wry");
        assert_eq!(syndication_token("1612345678901234567"), "3wpcb1zt");
        assert_eq!(syndication_token("20"), "6dq1a2xwd93");
    }

    #[test]
    fn a_post_from_the_embed_api_keeps_its_media_author_and_text() {
        let json: Value = serde_json::from_str(
            r#"{
                "__typename": "Tweet", "id_str": "77", "text": "Hello &amp; welcome https://t.co/a https://t.co/m",
                "created_at": "2024-03-01T10:00:00.000Z",
                "entities": { "urls": [{ "url": "https://t.co/a", "expanded_url": "https://example.com" }],
                              "media": [{ "url": "https://t.co/m" }] },
                "user": { "name": "Some One", "screen_name": "someone",
                          "profile_image_url_https": "https://pbs.twimg.com/p/a_normal.jpg" },
                "mediaDetails": [
                    { "type": "photo", "media_url_https": "https://pbs.twimg.com/media/ABC.jpg",
                      "original_info": { "width": 1200, "height": 800 } },
                    { "type": "video", "media_url_https": "https://pbs.twimg.com/poster.jpg",
                      "video_info": { "duration_millis": 4500, "variants": [
                          { "content_type": "video/mp4", "bitrate": 100, "url": "https://video.twimg.com/low.mp4" },
                          { "content_type": "application/x-mpegURL", "url": "https://video.twimg.com/a.m3u8" },
                          { "content_type": "video/mp4", "bitrate": 900, "url": "https://video.twimg.com/high.mp4" }
                      ] } }
                ]
            }"#,
        )
        .unwrap();
        let post = Post::from_embed(&json).unwrap();
        assert_eq!(post.url, "https://x.com/someone/status/77");
        assert_eq!(post.text, "Hello & welcome https://example.com");
        assert_eq!(post.title(), "Hello & welcome");
        assert_eq!(post.avatar.as_deref(), Some("https://pbs.twimg.com/p/a_bigger.jpg"));
        assert_eq!(post.posted, Some(1709287200000));
        assert_eq!(post.media.len(), 2);
        assert_eq!(post.media[0].url.as_deref(), Some("https://pbs.twimg.com/media/ABC?format=jpg&name=orig"));
        assert_eq!((post.media[0].width, post.media[0].height), (Some(1200), Some(800)));
        assert_eq!(post.media[1].kind, Attached::Video);
        assert_eq!(post.media[1].url.as_deref(), Some("https://video.twimg.com/high.mp4"));
        assert_eq!(post.media[1].duration, Some(4.5));
    }

    #[test]
    fn names_and_extensions_come_from_the_address() {
        assert_eq!(name_from_url("https://example.com/files/My%20Photo.JPG"), "My Photo");
        assert_eq!(download_extension("https://example.com/files/My%20Photo.JPEG?x=1", "image/jpeg"), "JPEG");
        assert_eq!(download_extension("https://example.com/files/photo.jpg", "image/png"), "png");
        assert_eq!(name_from_url("https://example.com/"), "example.com");
    }
}
