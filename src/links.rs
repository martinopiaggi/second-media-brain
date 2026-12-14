//! Importing from the web, as the web server does: X posts through X's public embed API, or fxtwitter when that
//! fails; pictures and videos by their address; any other page as a link card with its title, description and
//! picture. Nothing here needs an account or a key.

use std::{
    collections::{HashSet, VecDeque},
    f64::consts::PI,
    fs,
    io::Read,
    path::PathBuf,
    sync::{LazyLock, Mutex, PoisonError},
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
/// Of a page, only the start is read: the title and the metadata are in its head.
const PAGE_BYTES: u64 = 2_000_000;
const PICTURE_BYTES: u64 = 100 << 20;
const VIDEO_BYTES: u64 = 1 << 30;
/// Links fetched at once, as the server's IMPORT_CONCURRENCY.
const AT_ONCE: usize = 3;

static POST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:https?://)?(?:www\.|mobile\.|m\.)?(?:x|twitter|fxtwitter|vxtwitter|fixupx|fixvx|twittpr|nitter)\.(?:com|net|poast\.org)/(?:#!/)?(?:[A-Za-z0-9_]{1,30}|i(?:/web)?)/status(?:es)?/(\d{1,25})",
    )
    .expect("a valid pattern")
});
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s<>"'`]+"#).expect("a valid pattern"));
static META: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<meta\s[^>]*>").expect("a valid pattern"));
static ATTRIBUTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([a-zA-Z:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).expect("a valid pattern"));
static TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<title[^>]*>([^<]*)</title>").expect("a valid pattern"));

/// Something in pasted text that can be imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An X post, by its id.
    Post(String),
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

/// Every X post and other web address in the text, each once, the posts first, as the web app reads a paste.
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
    /// Why it failed: the label isn't in it.
    pub error: Option<String>,
}

/// Where an import goes, and what the person importing added to it.
#[derive(Debug, Default)]
pub struct Import {
    pub root: PathBuf,
    pub folder: Option<String>,
    /// The media addresses already in the library, which are skipped.
    pub known: HashSet<String>,
    pub tags: Vec<String>,
    pub notes: Option<String>,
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
        let known = Mutex::new(std::mem::take(&mut import.known));
        let importer = Importer { agent: agent(), store, known, import };
        thread::scope(|scope| {
            for _ in 0..AT_ONCE {
                scope.spawn(|| {
                    while let Some((at, target)) = queue.lock().unwrap_or_else(PoisonError::into_inner).pop_front() {
                        deliver(importer.import(at, &target));
                    }
                });
            }
        });
    })
}

struct Importer {
    agent: ureq::Agent,
    store: Store,
    known: Mutex<HashSet<String>>,
    import: Import,
}

impl Importer {
    fn import(&self, at: usize, target: &Target) -> Done {
        let mut done = Done { at, label: target.label(), added: Vec::new(), skipped: 0, error: None };
        let found = match target {
            Target::Post(id) => self.post(id, &mut done),
            Target::Link(url) => self.link(url, &mut done).or_else(|err| {
                // The first address's failure is the one to report: the others only stand in for it.
                let fallback = self.import.fallbacks.iter().find_map(|url| self.link(url, &mut done).ok());
                fallback.ok_or(err)
            }),
        };
        if let Err(err) = found {
            done.error = Some(format!("{err:#}"));
        }
        done
    }

    /// Claims a media address for this import: false when the library or another import already has it.
    fn claim(&self, media_url: &str) -> bool {
        self.known.lock().unwrap_or_else(PoisonError::into_inner).insert(media_url.to_string())
    }

    fn add(&self, item: NewItem, done: &mut Done) -> anyhow::Result<()> {
        let item = NewItem { tags: self.import.tags.clone(), notes: self.import.notes.clone(), ..item };
        done.added.push(self.store.add(item, self.import.folder.as_deref())?);
        Ok(())
    }

    /// The name given for what the link brings, else the one it came with.
    fn named(&self, found: String) -> String {
        self.import.name.clone().unwrap_or(found)
    }

    /// A post's photos, GIFs and videos, one item each; a post without media becomes a card of its text.
    fn post(&self, id: &str, done: &mut Done) -> anyhow::Result<()> {
        let post = self.fetch_post(id)?;
        let title = self.named(post.title());
        let item = |name: String| NewItem {
            name,
            source: "x",
            url: Some(post.url.clone()),
            author: post.author.clone(),
            author_handle: post.handle.clone(),
            author_avatar: post.avatar.clone(),
            text: Some(post.text.clone()).filter(|text| !text.is_empty()),
            posted: post.posted,
            ..NewItem::default()
        };
        if post.media.is_empty() {
            if !self.claim(&post.url) {
                done.skipped += 1;
                return Ok(());
            }
            return self
                .add(NewItem { kind: Some("bookmark"), media_url: Some(post.url.clone()), ..item(title) }, done);
        }
        let several = post.media.len() > 1;
        for (at, media) in post.media.iter().enumerate() {
            if !self.claim(&media.url) {
                done.skipped += 1;
                continue;
            }
            let name = if several { format!("{title} ({})", at + 1) } else { title.clone() };
            let base =
                NewItem { media_url: Some(media.url.clone()), width: media.width, height: media.height, ..item(name) };
            let new = match media.kind {
                Attached::Photo => {
                    let (bytes, mime) = self.download(&media.url, PICTURE_BYTES).or_else(|err| {
                        media.fallback.as_deref().map_or(Err(err), |url| self.download(url, PICTURE_BYTES))
                    })?;
                    let ext = ext_from_mime(&mime).unwrap_or("jpg").to_string();
                    NewItem { media: Some(Media::Bytes(bytes)), ext, mime: Some(mime), ..base }
                }
                Attached::Gif | Attached::Video => {
                    let file = self.save_video(&media.url, None)?;
                    let poster = media
                        .poster
                        .as_deref()
                        .and_then(|poster| {
                            self.download(&original_photo(poster), PICTURE_BYTES)
                                .or_else(|_| self.download(poster, PICTURE_BYTES))
                                .ok()
                        })
                        .map(|(bytes, _)| bytes);
                    NewItem {
                        kind: Some(if media.kind == Attached::Gif { "gif" } else { "video" }),
                        media: Some(Media::Move(file)),
                        ext: "mp4".into(),
                        mime: Some("video/mp4".into()),
                        duration: media.duration,
                        poster,
                        ..base
                    }
                }
            };
            self.add(new, done)?;
        }
        Ok(())
    }

    fn fetch_post(&self, id: &str) -> anyhow::Result<Post> {
        let embed =
            format!("https://cdn.syndication.twimg.com/tweet-result?id={id}&lang=en&token={}", syndication_token(id));
        let first = match self.json(&embed) {
            Ok(json) if json["id_str"].is_string() && json["__typename"] != "TweetTombstone" => {
                match Post::from_embed(&json) {
                    Some(post) if !post.media.is_empty() || !post.text.is_empty() => return Ok(post),
                    _ => "unavailable".to_string(),
                }
            }
            Ok(_) => "unavailable".to_string(),
            Err(err) => format!("{err:#}"),
        };
        let second = match self.json(&format!("https://api.fxtwitter.com/status/{id}")) {
            Ok(json) => match Post::from_fx(&json["tweet"]) {
                Some(post) => return Ok(post),
                None => json["message"].as_str().unwrap_or("no data").to_string(),
            },
            Err(err) => format!("{err:#}"),
        };
        bail!("couldn't read the post (embed: {first}; fxtwitter: {second})")
    }

    /// A picture or a video by its address, or else a page, as a link card with the page's picture when it has one.
    fn link(&self, url: &str, done: &mut Done) -> anyhow::Result<()> {
        if Url::parse(url).is_err() {
            bail!("not a web address");
        }
        if !self.claim(url) {
            done.skipped += 1;
            return Ok(());
        }
        let referer = self.import.page.as_deref();
        let mut response = self.request(url, "text/html,image/*,video/*,*/*", referer)?;
        let mime = content_type(&response);
        let ext = ext_from_mime(&mime).map(str::to_string).unwrap_or_else(|| ext_from_url(url));
        let base = NewItem {
            name: self.named(name_from_url(url)),
            source: "web",
            url: Some(referer.unwrap_or(url).to_string()),
            media_url: Some(url.to_string()),
            ..NewItem::default()
        };
        if mime.starts_with("image/") {
            let bytes = read_limited(&mut response, PICTURE_BYTES)?;
            return self.add(NewItem { media: Some(Media::Bytes(bytes)), ext, mime: Some(mime), ..base }, done);
        }
        if mime.starts_with("video/") || (!mime.contains("html") && kind_of(&ext) == "video") {
            drop(response);
            let file = self.save_video(url, referer)?;
            let ext = if ext.is_empty() { "mp4".to_string() } else { ext };
            let mime = if mime.is_empty() { "video/mp4".to_string() } else { mime };
            return self.add(
                NewItem { kind: Some("video"), media: Some(Media::Move(file)), ext, mime: Some(mime), ..base },
                done,
            );
        }
        let mut html = Vec::new();
        response.body_mut().as_reader().take(PAGE_BYTES).read_to_end(&mut html).context("reading the page")?;
        let page = Page::read(&String::from_utf8_lossy(&html), url);
        let card = NewItem {
            kind: Some("bookmark"),
            name: self.named(page.title),
            url: Some(url.to_string()),
            description: Some(page.description).filter(|text| !text.is_empty()),
            author: Some(page.site),
            ..base
        };
        let picture = page.image.and_then(|image| {
            let (bytes, mime) = self.download(&image, PICTURE_BYTES).ok()?;
            let ext = ext_from_mime(&mime).map(str::to_string).unwrap_or_else(|| ext_from_url(&image));
            image::guess_format(&bytes).is_ok().then_some((bytes, mime, ext))
        });
        let card = match picture {
            Some((bytes, mime, ext)) => NewItem { media: Some(Media::Bytes(bytes)), ext, mime: Some(mime), ..card },
            None => card,
        };
        self.add(card, done)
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
        if !response.status().is_success() {
            bail!("HTTP {} from {url}", response.status().as_u16());
        }
        Ok(response)
    }

    fn json(&self, url: &str) -> anyhow::Result<Value> {
        let mut response = self.get(url, "application/json")?;
        let bytes = read_limited(&mut response, PAGE_BYTES)?;
        serde_json::from_slice(&bytes).with_context(|| format!("reading the answer from {url}"))
    }

    fn download(&self, url: &str, limit: u64) -> anyhow::Result<(Vec<u8>, String)> {
        let mut response = self.get(url, "*/*")?;
        let mime = content_type(&response);
        Ok((read_limited(&mut response, limit)?, mime))
    }

    /// Streams a video into a file beside the library's media, from where adding it moves it into place.
    fn save_video(&self, url: &str, referer: Option<&str>) -> anyhow::Result<PathBuf> {
        let mut response = self.request(url, "video/*,*/*", referer)?;
        let dir = self.store.root().join("files");
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let path = dir.join(format!(".tmp-{}", crate::store::new_id()));
        let saved = (|| {
            let mut file = fs::File::create(&path)?;
            let copied = std::io::copy(&mut response.body_mut().as_reader().take(VIDEO_BYTES + 1), &mut file)?;
            if copied > VIDEO_BYTES {
                bail!("the video is larger than {} MB", VIDEO_BYTES >> 20);
            }
            anyhow::Ok(())
        })();
        if let Err(err) = saved {
            let _ = fs::remove_file(&path);
            return Err(err.context(format!("downloading {url}")));
        }
        Ok(path)
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attached {
    Photo,
    Gif,
    Video,
}

#[derive(Debug)]
struct Attachment {
    kind: Attached,
    url: String,
    /// A photo's address at its usual size, for when the original won't come.
    fallback: Option<String>,
    poster: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    duration: Option<f64>,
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
    /// From X's embed API, which the web app reads first.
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
            .filter_map(|media| {
                let width = number(&media["original_info"]["width"]);
                let height = number(&media["original_info"]["height"]);
                let poster = media["media_url_https"].as_str().map(str::to_string);
                if media["type"] == "photo" {
                    let url = poster.clone()?;
                    return Some(Attachment {
                        kind: Attached::Photo,
                        url: original_photo(&url),
                        fallback: Some(url),
                        poster: None,
                        width,
                        height,
                        duration: None,
                    });
                }
                let best = best_mp4(media["video_info"]["variants"].as_array()?)?;
                Some(Attachment {
                    kind: if media["type"] == "animated_gif" { Attached::Gif } else { Attached::Video },
                    url: best,
                    fallback: None,
                    poster,
                    width,
                    height,
                    duration: media["video_info"]["duration_millis"].as_f64().map(|millis| millis / 1000.),
                })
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

    /// From fxtwitter, the web app's second try.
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
            .filter_map(|media| {
                let url = media["url"].as_str()?.to_string();
                let (width, height) = (number(&media["width"]), number(&media["height"]));
                if media["type"] == "photo" {
                    return Some(Attachment {
                        kind: Attached::Photo,
                        url: original_photo(&url),
                        fallback: Some(url),
                        poster: None,
                        width,
                        height,
                        duration: None,
                    });
                }
                Some(Attachment {
                    kind: if media["type"] == "gif" { Attached::Gif } else { Attached::Video },
                    url,
                    fallback: None,
                    poster: media["thumbnail_url"].as_str().map(str::to_string),
                    width,
                    height,
                    duration: media["duration"].as_f64().filter(|seconds| *seconds > 0.),
                })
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

/// What a page says about itself, as the web app reads it.
#[derive(Debug, PartialEq)]
struct Page {
    title: String,
    description: String,
    site: String,
    image: Option<String>,
}

impl Page {
    fn read(html: &str, url: &str) -> Page {
        let mut meta: Vec<(String, String)> = Vec::new();
        for tag in META.find_iter(html) {
            let mut key = None;
            let mut content = None;
            for attribute in ATTRIBUTE.captures_iter(tag.as_str()) {
                let value = attribute.get(2).or(attribute.get(3)).map_or("", |value| value.as_str());
                match attribute[1].to_ascii_lowercase().as_str() {
                    "property" | "name" | "itemprop" if key.is_none() => key = Some(value.to_ascii_lowercase()),
                    "content" => content = Some(decode_entities(value)),
                    _ => {}
                }
            }
            if let (Some(key), Some(content)) = (key, content)
                && !key.is_empty()
                && !content.is_empty()
                && !meta.iter().any(|(have, _)| *have == key)
            {
                meta.push((key, content));
            }
        }
        let get = |keys: &[&str]| {
            keys.iter().find_map(|key| meta.iter().find(|(have, _)| have == key)).map(|(_, v)| v.clone())
        };
        let title =
            TITLE.captures(html).map(|found| decode_entities(&found[1]).trim().to_string()).filter(|t| !t.is_empty());
        let base = Url::parse(url).ok();
        Page {
            title: get(&["og:title", "twitter:title"]).or(title).unwrap_or_else(|| name_from_url(url)),
            description: get(&["og:description", "twitter:description", "description"]).unwrap_or_default(),
            site: get(&["og:site_name"]).unwrap_or_else(|| {
                base.as_ref().and_then(Url::host_str).unwrap_or("").trim_start_matches("www.").to_string()
            }),
            image: get(&["og:image:secure_url", "og:image", "twitter:image", "twitter:image:src"])
                .and_then(|image| base.as_ref()?.join(&image).ok())
                .map(String::from),
        }
    }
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

fn ext_from_url(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else { return String::new() };
    let path = parsed.path();
    match path.rsplit_once('.') {
        Some((_, ext)) if (2..=5).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            ext.to_ascii_lowercase()
        }
        _ => String::new(),
    }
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
    use super::*;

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
        assert_eq!(post.media[0].url, "https://pbs.twimg.com/media/ABC?format=jpg&name=orig");
        assert_eq!((post.media[0].width, post.media[0].height), (Some(1200), Some(800)));
        assert_eq!(post.media[1].kind, Attached::Video);
        assert_eq!(post.media[1].url, "https://video.twimg.com/high.mp4");
        assert_eq!(post.media[1].duration, Some(4.5));
    }

    #[test]
    fn a_page_is_read_for_its_title_description_site_and_picture() {
        let html = r#"<html><head><title>Plain &amp; title</title>
            <meta property="og:title" content="The &quot;real&quot; title">
            <meta name='description' content='What it is about'>
            <meta property="og:image" content="/pictures/cover.jpg">
            <meta property="og:title" content="A second title, ignored"></head></html>"#;
        let page = Page::read(html, "https://www.example.com/articles/one");
        assert_eq!(
            page,
            Page {
                title: "The \"real\" title".into(),
                description: "What it is about".into(),
                site: "example.com".into(),
                image: Some("https://www.example.com/pictures/cover.jpg".into()),
            }
        );
        let bare = Page::read("", "https://example.com/files/My%20Photo.JPG");
        assert_eq!(bare.title, "My Photo");
        assert_eq!(ext_from_url("https://example.com/files/My%20Photo.JPG?x=1"), "jpg");
        assert_eq!(name_from_url("https://example.com/"), "example.com");
    }
}
