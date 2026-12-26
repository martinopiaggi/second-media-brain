//! Colour search ranks images by the share of pixels near the requested colour in OKLab space.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use rayon::prelude::*;

use crate::{
    catalog::Tile,
    decode::{self, Fit},
    thumbs::{Cache, Level},
};

/// Cells per OKLab axis: about 3 ΔE wide, under one just-noticeable difference.
const BINS: usize = 24;
const LAB_MIN: [f32; 3] = [-0.1, -0.4, -0.4];
const LAB_MAX: [f32; 3] = [1.05, 0.4, 0.4];
/// The Gaussian's width, in OKLab units: about one just-noticeable difference.
const SIGMA: f32 = 0.045;
pub const MIN_SCORE: f32 = 0.02;
const SAMPLE: Fit = Fit::Area(128 * 128);

pub const RECOMMENDED: [&str; 8] =
    ["#ffffff", "#808080", "#000000", "#e53935", "#fb8c00", "#43a047", "#1e88e5", "#8e24aa"];

/// The colours of a picture: each occupied cell keeps the mean colour of its pixels, not the cell's centre, so a code
/// is compared with what is really there. Weights add up to one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Histogram {
    cells: Vec<[f32; 4]>,
}

impl Histogram {
    /// From pixels in GPUI's order, blue, green, red, alpha. Nearly transparent pixels don't count.
    pub fn from_bgra(pixels: &[u8]) -> Histogram {
        let mut sums = vec![[0f32; 4]; BINS * BINS * BINS];
        let mut total = 0f32;
        for &[blue, green, red, alpha] in pixels.as_chunks::<4>().0 {
            if alpha < 16 {
                continue;
            }
            let lab = oklab([red, green, blue]);
            let cell = &mut sums[(bin(lab[0], 0) * BINS + bin(lab[1], 1)) * BINS + bin(lab[2], 2)];
            cell[0] += lab[0];
            cell[1] += lab[1];
            cell[2] += lab[2];
            cell[3] += 1.;
            total += 1.;
        }
        let cells = sums
            .into_iter()
            .filter(|cell| cell[3] > 0.)
            .map(|[l, a, b, count]| [l / count, a / count, b / count, count / total])
            .collect();
        Histogram { cells }
    }

    /// The share of the picture that is perceptually `lab`.
    pub fn score(&self, lab: [f32; 3]) -> f32 {
        let spread = 1. / (2. * SIGMA * SIGMA);
        // Beyond about three and a half widths a cell can't change the ranking.
        let reach = SIGMA * SIGMA * 12.;
        self.cells
            .iter()
            .map(|&[l, a, b, weight]| {
                let distance = (l - lab[0]).powi(2) + (a - lab[1]).powi(2) + (b - lab[2]).powi(2);
                if distance > reach { 0. } else { weight * (-distance * spread).exp() }
            })
            .sum()
    }
}

/// One of a picture's main colours, and the share of the picture it covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swatch {
    pub rgb: [u8; 3],
    pub share: f32,
}

/// The colours of the items indexed so far, and which items were tried, so one whose picture can't be read isn't
/// read again each time. Also the main colours of the items someone looked at, and which were asked for.
#[derive(Debug, Default)]
pub struct Index {
    histograms: HashMap<String, Histogram>,
    tried: HashSet<String>,
    palettes: HashMap<String, Vec<Swatch>>,
    asked: HashSet<String>,
    reading: Reading,
}

/// What pictures are being read for. An index has another one once what is being read for it may be out of date.
#[derive(Debug, Default, Clone)]
pub struct Reading(Arc<()>);

impl Index {
    /// Take this when starting to read pictures, and add their colours only while it `is_current`.
    pub fn reading(&self) -> Reading {
        self.reading.clone()
    }

    pub fn is_current(&self, reading: &Reading) -> bool {
        Arc::ptr_eq(&self.reading.0, &reading.0)
    }

    /// Every picture may be read again, as its file may have arrived or changed. The colours known stay until then.
    pub fn retry(&mut self) {
        self.tried.clear();
        self.asked.clear();
        self.reading = Reading::default();
    }

    /// Drops what is known of items that are gone or have another picture.
    pub fn forget(&mut self, ids: &[String]) {
        for id in ids {
            self.histograms.remove(id);
            self.tried.remove(id);
            self.palettes.remove(id);
            self.asked.remove(id);
        }
        // Palettes being read are dropped too, so they must be asked for again.
        self.asked.retain(|id| self.palettes.contains_key(id));
        self.reading = Reading::default();
    }

    /// The items with a picture that haven't been tried yet, and their pictures.
    pub fn missing(&self, tiles: &[Tile]) -> Vec<(String, PathBuf)> {
        tiles
            .iter()
            .filter(|tile| !self.tried.contains(&tile.id))
            .filter_map(|tile| Some((tile.id.clone(), tile.picture_source()?.to_path_buf())))
            .collect()
    }

    /// Takes in what `index` made of `asked`.
    pub fn add(&mut self, asked: impl IntoIterator<Item = String>, made: Vec<(String, Histogram)>) {
        for id in asked {
            self.histograms.remove(&id);
            self.tried.insert(id);
        }
        self.histograms.extend(made);
    }

    pub fn get(&self, id: &str) -> Option<&Histogram> {
        self.histograms.get(id)
    }

    pub fn palette(&self, id: &str) -> Option<&[Swatch]> {
        self.palettes.get(id).map(Vec::as_slice)
    }

    /// Notes that the item's main colours are being read. False when they were already asked for.
    pub fn ask_palette(&mut self, id: &str) -> bool {
        self.asked.insert(id.to_string())
    }

    pub fn add_palette(&mut self, id: String, swatches: Vec<Swatch>) {
        self.palettes.insert(id, swatches);
    }
}

/// Keeps the items at `places` that are `color`, and, when `rank`, puts those that are most so first.
pub fn keep_matching(places: &mut Vec<usize>, tiles: &[Tile], index: &Index, color: [u8; 3], rank: bool) {
    let lab = oklab(color);
    let mut scored: Vec<(usize, f32)> = places
        .iter()
        .filter_map(|&at| Some((at, index.get(&tiles[at].id)?.score(lab))))
        .filter(|&(_, score)| score >= MIN_SCORE)
        .collect();
    if rank {
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    *places = scored.into_iter().map(|(at, _)| at).collect();
}

/// The histograms of the pictures, read from this device's thumbnails, which are made first where missing. A picture
/// that can't be read is left out. Runs on threads below normal priority, so the window stays smooth meanwhile.
pub fn index(pictures: Vec<(String, PathBuf)>, cache: &Cache) -> anyhow::Result<Vec<(String, Histogram)>> {
    let pool = rayon::ThreadPoolBuilder::new().start_handler(|_| crate::thumbs::lower_priority()).build()?;
    Ok(pool.install(|| {
        pictures
            .into_par_iter()
            .filter_map(|(id, source)| {
                let picture = cache.picture(&id, &source, Level::Small).ok()?;
                let histogram = Histogram::from_bgra(&decode::shrink(&picture, SAMPLE).pixels);
                Some((id, histogram))
            })
            .collect()
    }))
}

/// The main colours of the item's picture, read from its thumbnail.
pub fn palette_of(id: &str, source: &Path, cache: &Cache) -> anyhow::Result<Vec<Swatch>> {
    let picture = cache.picture(id, source, Level::Small)?;
    Ok(palette(&decode::shrink(&picture, Fit::Edge(56)).pixels))
}

/// Extract up to six swatches from BGRA pixels. Seed RGB k-means with the farthest colours,
/// merge similar clusters and discard those covering less than 2% of the image.
pub fn palette(pixels: &[u8]) -> Vec<Swatch> {
    const CLUSTERS: usize = 6;
    let points: Vec<[f32; 3]> =
        pixels.as_chunks::<4>().0.iter().map(|&[b, g, r, _]| [r, g, b].map(f32::from)).collect();
    if points.is_empty() {
        return Vec::new();
    }
    let nearest = |centers: &[[f32; 3]], point: &[f32; 3]| -> (usize, f32) {
        centers
            .iter()
            .map(|center| apart(point, center))
            .enumerate()
            .fold((0, f32::INFINITY), |best, (at, distance)| if distance < best.1 { (at, distance) } else { best })
    };
    let mut centers = vec![points[points.len() / 2]];
    while centers.len() < CLUSTERS {
        let farthest = points.iter().enumerate().step_by(3).fold((0, -1.), |best, (at, point)| {
            let distance = nearest(&centers, point).1;
            if distance > best.1 { (at, distance) } else { best }
        });
        centers.push(points[farthest.0]);
    }
    let mut counts = [0usize; CLUSTERS];
    for _ in 0..10 {
        let mut sums = [[0f32; 3]; CLUSTERS];
        counts.fill(0);
        for point in &points {
            let (at, _) = nearest(&centers, point);
            (0..3).for_each(|channel| sums[at][channel] += point[channel]);
            counts[at] += 1;
        }
        for ((center, sum), &count) in centers.iter_mut().zip(&sums).zip(&counts) {
            if count > 0 {
                *center = sum.map(|total| total / count as f32);
            }
        }
    }
    let mut clusters: Vec<([f32; 3], usize)> =
        centers.into_iter().zip(counts).filter(|&(_, count)| count > 0).collect();
    clusters.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    let mut merged: Vec<([f32; 3], usize)> = Vec::new();
    for (center, count) in clusters {
        match merged.iter_mut().find(|(kept, _)| apart(kept, &center) < 18. * 18. * 3.) {
            Some(near) => near.1 += count,
            None => merged.push((center, count)),
        }
    }
    let total = points.len() as f32;
    merged
        .into_iter()
        .map(|(center, count)| Swatch { rgb: center.map(|value| value.round() as u8), share: count as f32 / total })
        .filter(|swatch| swatch.share >= 0.02)
        .take(CLUSTERS)
        .collect()
}

/// Perceptual RGB weighting gives green more influence than red or blue.
fn apart(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    let (red, green, blue) = ((a[0] - b[0]).powi(2), (a[1] - b[1]).powi(2), (a[2] - b[2]).powi(2));
    red * 0.3 + green * 0.59 + blue * 0.11 + (red + green + blue) * 0.3
}

/// Accepts `#rgb`, `#rrggbb`, `rrggbb` or `rgb(r, g, b)`.
pub fn parse(text: &str) -> Option<[u8; 3]> {
    let text = text.trim().to_ascii_lowercase();
    if let Some(inner) = text.strip_prefix("rgba(").or_else(|| text.strip_prefix("rgb(")) {
        let mut channels = inner.trim_end_matches(')').split(',').map(|part| part.trim().parse::<u8>().ok());
        return Some([channels.next()??, channels.next()??, channels.next()??]);
    }
    let digits = text.strip_prefix('#').unwrap_or(&text);
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let value = |hex: &str| u8::from_str_radix(hex, 16).ok();
    match digits.len() {
        3 => {
            let doubled: String = digits.chars().flat_map(|digit| [digit, digit]).collect();
            parse(&doubled)
        }
        6 => Some([value(&digits[0..2])?, value(&digits[2..4])?, value(&digits[4..6])?]),
        _ => None,
    }
}

pub fn to_hex([red, green, blue]: [u8; 3]) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// Björn Ottosson's OKLab: lightness about 0 to 1, a and b about -0.4 to 0.4.
pub fn oklab([red, green, blue]: [u8; 3]) -> [f32; 3] {
    let (r, g, b) = (LINEAR[red as usize], LINEAR[green as usize], LINEAR[blue as usize]);
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// sRGB bytes as linear light, worked out once rather than for every pixel.
static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|byte| {
        let value = byte as f32 / 255.;
        if value <= 0.040_45 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    })
});

fn bin(value: f32, axis: usize) -> usize {
    let share = (value - LAB_MIN[axis]) / (LAB_MAX[axis] - LAB_MIN[axis]);
    ((share * BINS as f32).floor().max(0.) as usize).min(BINS - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(colors: &[([u8; 3], usize)]) -> Vec<u8> {
        colors.iter().flat_map(|&([r, g, b], count)| [b, g, r, 255].repeat(count)).collect()
    }

    #[test]
    fn parses_hex_and_rgb_colour_codes() {
        assert_eq!(parse("#1E88E5"), Some([0x1e, 0x88, 0xe5]));
        assert_eq!(parse("1e88e5"), Some([0x1e, 0x88, 0xe5]));
        assert_eq!(parse(" #f00 "), Some([255, 0, 0]));
        assert_eq!(parse("rgb(30, 136, 229)"), Some([30, 136, 229]));
        assert_eq!(parse("rgba(1,2,3,0.5)"), Some([1, 2, 3]));
        assert_eq!(parse("rgb(300, 0, 0)"), None);
        assert_eq!(parse("red"), None);
        assert_eq!(parse("#12345"), None);
        assert_eq!(to_hex([0x1e, 0x88, 0xe5]), "#1e88e5");
    }

    #[test]
    fn oklab_matches_the_reference_values() {
        let close = |got: [f32; 3], want: [f32; 3]| got.iter().zip(want).all(|(got, want)| (got - want).abs() < 1e-3);
        assert!(close(oklab([255, 255, 255]), [1.0, 0.0, 0.0]));
        assert!(close(oklab([0, 0, 0]), [0.0, 0.0, 0.0]));
        assert!(close(oklab([255, 0, 0]), [0.627_955, 0.224_863, 0.125_846]));
        assert!(close(oklab([0, 0, 255]), [0.452_014, -0.032_457, -0.311_528]));
    }

    #[test]
    fn a_picture_scores_by_how_much_of_it_is_the_colour() {
        let red = [229, 57, 53];
        let histogram = Histogram::from_bgra(&picture(&[(red, 30), ([30, 136, 229], 70)]));
        let total: f32 = histogram.cells.iter().map(|cell| cell[3]).sum();
        assert!((total - 1.).abs() < 1e-5);
        assert!((histogram.score(oklab(red)) - 0.3).abs() < 0.01);
        assert!(histogram.score(oklab([235, 60, 50])) < histogram.score(oklab(red)), "the exact code ranks first");
        assert!(histogram.score(oklab([67, 160, 71])) < MIN_SCORE, "green is not in it");
    }

    #[test]
    fn transparent_pixels_are_not_a_colour() {
        let mut pixels = picture(&[([0, 0, 0], 50)]);
        pixels.extend([255, 255, 255, 0].repeat(50));
        let histogram = Histogram::from_bgra(&pixels);
        assert!((histogram.score(oklab([0, 0, 0])) - 1.).abs() < 1e-3);
        assert_eq!(histogram.score(oklab([255, 255, 255])), 0.);
    }

    #[test]
    fn matching_keeps_the_items_of_that_colour_most_first() {
        let tile = |id: &str| Tile::from_item(crate::catalog::tests::item(id, 1), None, None);
        let tiles = vec![tile("mostly"), tile("none"), tile("some"), tile("unindexed")];
        let red = [229, 57, 53];
        let mut index = Index::default();
        let made = vec![
            ("mostly".to_string(), Histogram::from_bgra(&picture(&[(red, 90), ([0, 0, 0], 10)]))),
            ("none".to_string(), Histogram::from_bgra(&picture(&[([0, 0, 0], 100)]))),
            ("some".to_string(), Histogram::from_bgra(&picture(&[(red, 20), ([0, 0, 0], 80)]))),
        ];
        let ids: Vec<String> = made.iter().map(|(id, _)| id.clone()).collect();
        index.add(ids, made);
        let mut ranked = vec![0, 1, 2, 3];
        keep_matching(&mut ranked, &tiles, &index, red, true);
        assert_eq!(ranked, [0, 2]);
        let mut kept = vec![2, 1, 0];
        keep_matching(&mut kept, &tiles, &index, red, false);
        assert_eq!(kept, [2, 0], "without ranking, the order stays");
    }

    #[test]
    fn a_palette_is_the_main_colours_most_first() {
        let swatches = palette(&picture(&[([229, 57, 53], 60), ([30, 136, 229], 39), ([0, 255, 0], 1)]));
        let colors: Vec<[u8; 3]> = swatches.iter().map(|swatch| swatch.rgb).collect();
        assert_eq!(colors, [[229, 57, 53], [30, 136, 229]], "1% of green is too little to name");
        assert!((swatches[0].share - 0.6).abs() < 1e-6);
        let shades = palette(&picture(&[([200, 30, 30], 50), ([205, 32, 30], 50)]));
        assert_eq!(shades.len(), 1, "near twins are one colour");
        assert!((shades[0].share - 1.).abs() < 1e-6);
        assert!(palette(&[]).is_empty());
    }

    #[test]
    fn a_palette_is_asked_for_once() {
        let mut index = Index::default();
        assert!(index.ask_palette("a"));
        assert!(!index.ask_palette("a"));
        assert_eq!(index.palette("a"), None, "still being read");
        index.add_palette("a".into(), vec![Swatch { rgb: [1, 2, 3], share: 1. }]);
        assert_eq!(index.palette("a").map(<[Swatch]>::len), Some(1));
    }

    #[test]
    fn retrying_reads_every_picture_again_and_keeps_what_is_known_until_then() {
        let mut tile = Tile::from_item(crate::catalog::tests::item("a", 1), None, None);
        tile.file = Some("a.jpg".into());
        let tiles = [tile];
        let red = Histogram::from_bgra(&picture(&[([229, 57, 53], 10)]));
        let mut index = Index::default();
        let before = index.reading();
        index.add(["a".to_string()], vec![("a".into(), red)]);
        index.ask_palette("a");
        index.add_palette("a".into(), vec![Swatch { rgb: [229, 57, 53], share: 1. }]);
        index.retry();
        assert!(!index.is_current(&before));
        assert_eq!(index.missing(&tiles).len(), 1);
        assert!(index.get("a").is_some() && index.palette("a").is_some());
        assert!(index.ask_palette("a"));
        index.add(["a".to_string()], Vec::new());
        assert!(index.get("a").is_none(), "its picture can't be read any more");
        assert!(!Index::default().is_current(&index.reading()), "another library's index is another one");
    }

    #[test]
    fn forgetting_an_item_drops_its_colours_and_what_is_being_read() {
        let mut index = Index::default();
        let ids = ["gone", "kept"].map(String::from);
        index.add(ids.clone(), ids.iter().map(|id| (id.clone(), Histogram::default())).collect());
        ids.iter().for_each(|id| assert!(index.ask_palette(id)));
        index.add_palette("gone".into(), Vec::new());
        index.add_palette("kept".into(), Vec::new());
        assert!(index.ask_palette("under way"));
        let before = index.reading();
        index.forget(&ids[..1]);
        assert!(!index.is_current(&before));
        assert!(index.get("gone").is_none() && index.palette("gone").is_none());
        assert!(index.get("kept").is_some() && index.palette("kept").is_some());
        assert!(index.ask_palette("gone") && index.ask_palette("under way") && !index.ask_palette("kept"));
    }

    #[test]
    fn the_index_asks_only_for_pictures_not_tried_yet() {
        let mut tiles: Vec<Tile> =
            ["a", "b", "c"].iter().map(|id| Tile::from_item(crate::catalog::tests::item(id, 1), None, None)).collect();
        tiles[0].file = Some("a.jpg".into());
        tiles[1].thumb = Some("b.webp".into());
        let mut index = Index::default();
        let missing = index.missing(&tiles);
        assert_eq!(missing, [("a".to_string(), PathBuf::from("a.jpg")), ("b".to_string(), PathBuf::from("b.webp"))]);
        index.add(missing.into_iter().map(|(id, _)| id), Vec::new());
        assert!(index.missing(&tiles).is_empty(), "a picture that couldn't be read isn't read again");
    }
}
