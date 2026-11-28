use crate::catalog::Tile;

/// How the grid arranges items; the same three the web app offers, computed the same way (web/src/lib/layout.ts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Layout {
    #[serde(rename = "Waterfall")]
    Masonry,
    Justified,
    Grid,
}

impl Layout {
    pub const ALL: [Layout; 3] = [Layout::Masonry, Layout::Justified, Layout::Grid];

    pub fn label(self) -> &'static str {
        match self {
            Layout::Masonry => "Waterfall",
            Layout::Justified => "Justified",
            Layout::Grid => "Grid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }

    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

/// Boxes for every item and the height they take, indexed so that finding the boxes in a band of the grid costs a
/// binary search rather than a pass over every item.
#[derive(Debug, Clone, Default)]
pub struct Arrangement {
    pub boxes: Vec<Rect>,
    pub height: f32,
    /// How far down the boxes up to each one reach: it never decreases.
    reach: Vec<f32>,
    /// Where the first of the boxes from each one on starts: it never decreases either.
    floor: Vec<f32>,
}

impl Arrangement {
    pub fn new(boxes: Vec<Rect>, height: f32) -> Self {
        let reach = boxes
            .iter()
            .scan(f32::MIN, |lowest, rect| {
                *lowest = lowest.max(rect.bottom());
                Some(*lowest)
            })
            .collect();
        let mut floor: Vec<f32> = boxes
            .iter()
            .rev()
            .scan(f32::MAX, |highest, rect| {
                *highest = highest.min(rect.y);
                Some(*highest)
            })
            .collect();
        floor.reverse();
        Arrangement { boxes, height, reach, floor }
    }

    /// The boxes that reach into the band from `top` to `bottom`, in order.
    pub fn within(&self, top: f32, bottom: f32) -> impl Iterator<Item = usize> + '_ {
        let start = self.reach.partition_point(|&lowest| lowest <= top);
        let end = self.floor.partition_point(|&highest| highest < bottom);
        (start..end.max(start)).filter(move |&index| {
            let rect = &self.boxes[index];
            rect.y < bottom && rect.bottom() > top
        })
    }

    /// The box under a point, if any.
    pub fn at(&self, point: (f32, f32)) -> Option<usize> {
        self.within(point.1 - 1., point.1 + 1.).find(|&index| self.boxes[index].contains(point))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

pub const LAYOUT_GAP: f32 = 12.0;

/// Height over width, kept between 0.28 and 3 so no tile becomes a sliver. A link without a picture is taller the
/// more text it has.
pub fn aspect(tile: &Tile) -> f32 {
    if let (Some(w), Some(h)) = (tile.width, tile.height)
        && w > 0
        && h > 0
    {
        return (h as f32 / w as f32).clamp(0.28, 3.);
    }
    if tile.kind == "bookmark" {
        let length = tile.about.len().max(tile.name.len()) as f32;
        return (0.55 + length / 320.).min(1.4);
    }
    1.0
}

/// Boxes for items of the given aspects in a column `width` wide. `size` is the wanted tile width; `caption` the
/// height of the text under each tile.
pub fn arrange(aspects: &[f32], width: f32, mode: Layout, size: f32, caption: f32) -> Arrangement {
    let (boxes, height) = place(aspects, width, mode, size, caption);
    Arrangement::new(boxes, height)
}

fn place(aspects: &[f32], width: f32, mode: Layout, size: f32, caption: f32) -> (Vec<Rect>, f32) {
    if width <= 0. || aspects.is_empty() {
        return (Vec::new(), 0.);
    }
    if mode == Layout::Justified {
        return justified(aspects, width, size, caption);
    }
    let columns = ((width + LAYOUT_GAP) / (size + LAYOUT_GAP)).round().max(1.) as usize;
    let column_width = (width - LAYOUT_GAP * (columns - 1) as f32) / columns as f32;
    if mode == Layout::Grid {
        let h = column_width + caption;
        let boxes = (0..aspects.len())
            .map(|i| Rect {
                x: (i % columns) as f32 * (column_width + LAYOUT_GAP),
                y: (i / columns) as f32 * (h + LAYOUT_GAP),
                w: column_width,
                h,
            })
            .collect();
        let rows = aspects.len().div_ceil(columns) as f32;
        return (boxes, rows * (h + LAYOUT_GAP) - LAYOUT_GAP);
    }
    let mut heights = vec![0f32; columns];
    let boxes = aspects
        .iter()
        .map(|aspect| {
            let mut column = 0;
            for k in 1..columns {
                if heights[k] < heights[column] - 1. {
                    column = k;
                }
            }
            let h = (column_width * aspect).round() + caption;
            let rect = Rect { x: column as f32 * (column_width + LAYOUT_GAP), y: heights[column], w: column_width, h };
            heights[column] += h + LAYOUT_GAP;
            rect
        })
        .collect();
    let height = heights.iter().copied().fold(0., f32::max) - LAYOUT_GAP;
    (boxes, height.max(0.))
}

fn justified(aspects: &[f32], width: f32, size: f32, caption: f32) -> (Vec<Rect>, f32) {
    let target = size * 0.8;
    let mut boxes = vec![Rect { x: 0., y: 0., w: 0., h: 0. }; aspects.len()];
    let mut y = 0f32;
    let mut row: Vec<usize> = Vec::new();
    let mut ratio_sum = 0f32;
    let mut flush = |row: &mut Vec<usize>, ratio_sum: &mut f32, y: &mut f32, last: bool| {
        if row.is_empty() {
            return;
        }
        let available = width - LAYOUT_GAP * (row.len() - 1) as f32;
        let mut h = available / *ratio_sum;
        // the trailing row keeps its natural height instead of being blown up to fill the width
        let stretch = !(last && h > target * 1.25);
        if !stretch {
            h = target;
        }
        let mut x = 0f32;
        for (k, index) in row.iter().enumerate() {
            let w = if stretch && k == row.len() - 1 { width - x } else { h / aspects[*index] };
            boxes[*index] = Rect { x, y: *y, w, h: h + caption };
            x += w + LAYOUT_GAP;
        }
        *y += h + caption + LAYOUT_GAP;
        row.clear();
        *ratio_sum = 0.;
    };
    for (index, aspect) in aspects.iter().enumerate() {
        row.push(index);
        ratio_sum += 1. / aspect;
        if ratio_sum * target + LAYOUT_GAP * (row.len() - 1) as f32 >= width {
            flush(&mut row, &mut ratio_sum, &mut y, false);
        }
    }
    flush(&mut row, &mut ratio_sum, &mut y, true);
    (boxes, (y - LAYOUT_GAP).max(0.))
}

/// The box an arrow key moves to: the previous or next item for left and right, and for up and down the nearest
/// box above or below, preferring the one most in line with the current one.
pub fn neighbor(boxes: &[Rect], from: usize, direction: Direction) -> Option<usize> {
    let current = boxes.get(from)?;
    match direction {
        Direction::Left => from.checked_sub(1),
        Direction::Right => (from + 1 < boxes.len()).then_some(from + 1),
        Direction::Up | Direction::Down => {
            let center = current.x + current.w / 2.;
            let down = direction == Direction::Down;
            boxes
                .iter()
                .enumerate()
                .filter(|(index, rect)| {
                    *index != from
                        && if down { rect.y >= current.y + current.h - 1. } else { rect.y + rect.h <= current.y + 1. }
                })
                .min_by(|(_, a), (_, b)| {
                    let score = |rect: &Rect| {
                        let gap = if down { rect.y - (current.y + current.h) } else { current.y - (rect.y + rect.h) };
                        let overlaps = rect.x <= center && center <= rect.x + rect.w;
                        let off = (rect.x + rect.w / 2. - center).abs();
                        (if overlaps { 0. } else { 1. }, gap, off)
                    };
                    score(a).partial_cmp(&score(b)).unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(index, _)| index)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masonry_drops_each_tile_into_the_shortest_column() {
        let Arrangement { boxes, height, .. } = arrange(&[1., 2., 1., 1.], 212., Layout::Masonry, 100., 0.);
        assert_eq!(boxes.len(), 4);
        assert_eq!((boxes[0].x, boxes[0].y, boxes[0].h), (0., 0., 100.));
        assert_eq!((boxes[1].x, boxes[1].y, boxes[1].h), (112., 0., 200.));
        assert_eq!((boxes[2].x, boxes[2].y), (0., 112.));
        assert_eq!((boxes[3].x, boxes[3].y), (112., 212.));
        assert_eq!(height, 312.);
    }

    #[test]
    fn grid_rows_are_square_plus_caption() {
        let Arrangement { boxes, height, .. } = arrange(&[1., 3., 0.5], 212., Layout::Grid, 100., 20.);
        assert_eq!(boxes[2], Rect { x: 0., y: 132., w: 100., h: 120. });
        assert_eq!(height, 252.);
    }

    #[test]
    fn justified_rows_fill_the_width_except_the_last() {
        let boxes = arrange(&[1., 1., 1., 1., 1.], 300., Layout::Justified, 125., 0.).boxes;
        let first_row: Vec<_> = boxes.iter().filter(|rect| rect.y == 0.).collect();
        let right = first_row.iter().map(|rect| rect.x + rect.w).fold(0., f32::max);
        assert!((right - 300.).abs() < 0.01);
        let last = boxes.last().unwrap();
        assert_eq!(last.h, 100.);
    }

    #[test]
    fn arrows_move_across_and_down_the_columns() {
        let boxes = arrange(&[1., 2., 1., 1.], 212., Layout::Masonry, 100., 0.).boxes;
        assert_eq!(neighbor(&boxes, 0, Direction::Down), Some(2));
        assert_eq!(neighbor(&boxes, 2, Direction::Up), Some(0));
        assert_eq!(neighbor(&boxes, 1, Direction::Down), Some(3));
        assert_eq!(neighbor(&boxes, 3, Direction::Down), None);
        assert_eq!(neighbor(&boxes, 0, Direction::Right), Some(1));
        assert_eq!(neighbor(&boxes, 0, Direction::Left), None);
    }

    #[test]
    fn a_band_finds_exactly_the_boxes_a_full_pass_would() {
        let aspects: Vec<f32> = (0..500).map(|i| 0.3 + ((i * 37) % 23) as f32 / 9.).collect();
        for mode in Layout::ALL {
            let arrangement = arrange(&aspects, 1000., mode, 160., 30.);
            for top in [-50., 0., 333., 1234.5, arrangement.height - 10., arrangement.height + 100.] {
                let bottom = top + 700.;
                let fast: Vec<usize> = arrangement.within(top, bottom).collect();
                let full: Vec<usize> = (0..arrangement.boxes.len())
                    .filter(|&i| arrangement.boxes[i].y < bottom && arrangement.boxes[i].bottom() > top)
                    .collect();
                assert_eq!(fast, full, "{mode:?} at {top}");
            }
            let first = arrangement.boxes[0];
            assert_eq!(arrangement.at((first.x + 1., first.y + 1.)), Some(0));
        }
    }
}
