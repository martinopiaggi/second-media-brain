//! Build the colour index on demand from local thumbnails.

use std::path::Path;

use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px, rgb};
use second_media_brain::color::{self, RECOMMENDED};

use super::{Gallery, GalleryEvent, input::InputEvent, theme::*};

impl Gallery {
    /// Shows only the pictures that hold `color`, most of it first, or every picture again.
    pub(super) fn set_color(&mut self, color: Option<[u8; 3]>, cx: &mut Context<Self>) {
        let code = color.map(color::to_hex);
        self.color_code.update(cx, |input, cx| input.set_text(code.clone().unwrap_or_default(), cx));
        if code != self.query.color {
            self.set_query(|query| query.color = code, cx);
        }
        self.index_colors(cx);
    }

    /// Reads, in the background, the colours of the pictures not read yet, then shows what matches.
    pub(super) fn index_colors(&mut self, cx: &mut Context<Self>) {
        if self.indexing_colors || self.query.color.is_none() {
            return;
        }
        let missing = self.colors.missing(&self.tiles);
        if missing.is_empty() {
            return;
        }
        let reading = self.colors.reading();
        self.indexing_colors = true;
        self.status = format!("Reading the colours of {}\u{2026}", plural(missing.len())).into();
        cx.notify();
        let asked: Vec<String> = missing.iter().map(|(id, _)| id.clone()).collect();
        let cache = self.thumbs.read(cx).cache().clone();
        let task = cx.background_spawn(async move { color::index(missing, &cache) });
        cx.spawn(async move |this, cx| {
            let made = task.await;
            let _ = this.update(cx, |this, cx| {
                if !this.colors.is_current(&reading) {
                    return;
                }
                this.indexing_colors = false;
                let succeeded = made.is_ok();
                this.status = match made {
                    Ok(made) => {
                        let read = made.len();
                        this.colors.add(asked, made);
                        format!("Read the colours of {}", plural(read)).into()
                    }
                    Err(err) => format!("Couldn't read the colours: {err:#}").into(),
                };
                if this.query.color.is_some() {
                    this.refresh();
                    cx.emit(GalleryEvent::ViewChanged);
                    if succeeded {
                        this.index_colors(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the colours of every picture again, whether or not reading them worked before.
    pub(super) fn retry_colors(&mut self, cx: &mut Context<Self>) {
        self.colors.retry();
        self.indexing_colors = false;
        self.read_colors(cx);
    }

    /// Drops the colours of items that are gone or have another picture. Follow it with `read_colors`.
    pub(super) fn forget_colors(&mut self, ids: &[String]) {
        if !ids.is_empty() {
            self.colors.forget(ids);
            self.indexing_colors = false;
        }
    }

    /// Reads the colours that are in use and not known: the selected item's, and every picture's to search by one.
    pub(super) fn read_colors(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.single().map(|tile| tile.id.clone()) {
            self.request_palette(&id, cx);
        }
        self.index_colors(cx);
    }

    /// Reads the main colours of the item's picture in the background, the first time it is asked for.
    pub(super) fn request_palette(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(source) = self.tile(id).and_then(|tile| tile.picture_source()).map(Path::to_path_buf) else { return };
        if !self.colors.ask_palette(id) {
            return;
        }
        let reading = self.colors.reading();
        let cache = self.thumbs.read(cx).cache().clone();
        let id = id.to_string();
        let task = cx.background_spawn({
            let id = id.clone();
            async move { color::palette_of(&id, &source, &cache) }
        });
        cx.spawn(async move |this, cx| {
            // A picture that can't be read has no colours to show; its thumbnail says so already.
            let swatches = task.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.colors.is_current(&reading) {
                    this.colors.add_palette(id, swatches);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn on_color_code(&mut self, event: InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Submitted => {
                let text = self.color_code.read(cx).text().trim().to_string();
                match color::parse(&text) {
                    Some(rgb) => self.set_color(Some(rgb), cx),
                    None if text.is_empty() => self.set_color(None, cx),
                    None => {
                        self.status = format!("{text} isn't a colour: try #1e88e5, #f00 or rgb(30, 136, 229)").into();
                        cx.notify();
                    }
                }
            }
            InputEvent::Cancelled => {
                self.dismiss(cx);
                window.focus(&self.focus, cx);
            }
            InputEvent::Edited | InputEvent::Blurred => {}
        }
    }

    pub(super) fn swatch_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.query.color.clone();
        let swatches = RECOMMENDED.iter().enumerate().map(|(index, &code)| {
            let on = current.as_deref() == Some(code);
            div()
                .id(("swatch", index))
                .size(px(18.))
                .circular()
                .cursor_pointer()
                .bg(rgb(hex(code).unwrap_or_default()))
                .border_2()
                .border_color(paint(if on { ACCENT } else { BORDER }))
                .hover(|style| style.border_color(paint(TEXT)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = if on { None } else { color::parse(code) };
                    this.set_color(next, cx);
                }))
        });
        div().h(px(28.)).px(px(10.)).flex().flex_row().items_center().gap(px(6.)).children(swatches).into_any_element()
    }

    /// Any colour, by its code: Enter searches it, an empty field searches none.
    pub(super) fn color_code_row(&self) -> AnyElement {
        let hint: SharedString = match self.indexing_colors {
            true => "Reading colours\u{2026}".into(),
            false => "Enter searches it".into(),
        };
        div()
            .h(px(36.))
            .px(px(8.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(self.color_code.clone()))
            .child(div().flex_shrink_0().text_xs().text_color(paint(FAINT)).child(hint))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use second_media_brain::catalog;

    use super::super::{Gallery, input::InputEvent, tests::color_pictures};

    const RED: [u8; 3] = [229, 57, 53];
    const BLUE: [u8; 3] = [30, 136, 229];

    fn names(gallery: &Gallery) -> Vec<String> {
        gallery.shown.iter().map(|&at| gallery.tiles[at].name.clone()).collect()
    }

    #[gpui::test]
    fn a_colour_shows_the_pictures_that_hold_it(cx: &mut TestAppContext) {
        // The colours are read on real threads, and the thumbnails made on others.
        cx.executor().allow_parking();
        let dir = color_pictures(&[("Tomato", RED), ("Sky", BLUE), ("Brick", [220, 60, 50])]);
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));

        gallery.update(cx, |gallery, cx| gallery.set_color(Some(RED), cx));
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, _| {
            assert!(!gallery.indexing_colors);
            assert_eq!(names(gallery), ["Tomato", "Brick"], "the exact colour first, a close one after");
            assert_eq!(gallery.query.filters(), 1);
        });

        gallery.update_in(cx, |gallery, window, cx| {
            gallery.color_code.update(cx, |input, cx| input.set_text("#1e88e5", cx));
            gallery.on_color_code(InputEvent::Submitted, window, cx);
        });
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, _| assert_eq!(names(gallery), ["Sky"]));

        gallery.update_in(cx, |gallery, window, cx| {
            gallery.color_code.update(cx, |input, cx| input.set_text("not a colour", cx));
            gallery.on_color_code(InputEvent::Submitted, window, cx);
        });
        gallery.read_with(cx, |gallery, cx| {
            assert_eq!(names(gallery), ["Sky"], "a code that isn't one changes nothing");
            assert!(gallery.status.contains("isn't a colour"));
            assert_eq!(gallery.color_code.read(cx).text(), "not a colour");
        });

        gallery.update(cx, |gallery, cx| gallery.set_color(None, cx));
        gallery.read_with(cx, |gallery, cx| {
            assert_eq!(names(gallery).len(), 3);
            assert_eq!(gallery.color_code.read(cx).text(), "");
        });
    }

    #[gpui::test]
    fn an_item_shows_its_main_colours(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = color_pictures(&[("Tomato", RED)]);
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        gallery.update(cx, |gallery, cx| gallery.select_only("item0", cx));
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, _| {
            let swatches = gallery.colors.palette("item0").expect("the inspector asked for them");
            assert_eq!(swatches.len(), 1);
            assert!(swatches[0].rgb.iter().zip(RED).all(|(got, want)| got.abs_diff(want) <= 3));
        });
    }

    #[gpui::test]
    fn reloading_reads_the_colours_of_an_original_that_arrived(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = color_pictures(&[("Tomato", RED), ("Late", RED)]);
        let original = dir.path().join("files/Late.png");
        let bytes = std::fs::read(&original).unwrap();
        std::fs::remove_file(&original).unwrap();
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        gallery.update(cx, |gallery, cx| {
            gallery.select_only("item1", cx);
            gallery.request_palette("item1", cx);
            gallery.set_color(Some(RED), cx);
            assert!(gallery.selected_ids().is_empty(), "a pending colour search cannot act on hidden items");
        });
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, _| {
            assert_eq!(names(gallery), ["Tomato"]);
            assert_eq!(gallery.colors.palette("item1"), Some(&[][..]));
        });

        std::fs::write(&original, bytes).unwrap();
        gallery.update(cx, |gallery, cx| {
            gallery.reload_metadata(cx);
            gallery.request_palette("item1", cx);
            assert_eq!(names(gallery), ["Tomato"], "what is known stays meanwhile");
        });
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, _| {
            assert!(!gallery.indexing_colors);
            assert_eq!(names(gallery).len(), 2);
            assert_eq!(gallery.colors.palette("item1").map(<[_]>::len), Some(1));
            assert!(gallery.selection.is_empty(), "late matches must not silently restore a selection");
        });
    }

    #[gpui::test]
    fn colours_being_read_for_another_library_or_an_earlier_reload_are_dropped(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (red, blue) = (color_pictures(&[("Tomato", RED)]), color_pictures(&[("Sky", BLUE)]));
        let load = |dir: &tempfile::TempDir| catalog::load(dir.path(), None).unwrap();
        let first = load(&red);
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(first, window, cx));
        // Everything is asked for before anything is answered.
        gallery.update_in(cx, |gallery, window, cx| {
            gallery.set_color(Some(RED), cx);
            gallery.request_palette("item0", cx);
            gallery.switch_library(load(&blue), window, cx);
            gallery.set_color(Some(BLUE), cx);
            gallery.request_palette("item0", cx);
            gallery.reload_metadata(cx);
            gallery.request_palette("item0", cx);
        });
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, _| {
            assert!(!gallery.indexing_colors);
            assert_eq!(names(gallery), ["Sky"]);
            let swatches = gallery.colors.palette("item0").unwrap();
            assert!(swatches[0].rgb.iter().zip(BLUE).all(|(got, want)| got.abs_diff(want) <= 3));
        });
    }
}
