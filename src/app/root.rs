use std::path::{Path, PathBuf};

use futures::channel::oneshot;
use gpui::{App, Context, Entity, Focusable, FontWeight, PathPromptOptions, SharedString, Window, div, prelude::*, px};
use second_media_brain::{
    catalog::{self, Catalog},
    store,
};

use super::{Gallery, theme::*};

/// The window's content: the library, or, until one opens, a way to choose or make one.
pub struct Root {
    pub(super) gallery: Option<Entity<Gallery>>,
    /// Why no library is open, once opening one failed.
    pub(super) problem: Option<SharedString>,
    opening: bool,
}

impl Root {
    /// `opened` is the library named at startup, if any, as it loaded.
    pub fn new(opened: Option<anyhow::Result<Catalog>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut root = Root { gallery: None, problem: None, opening: false };
        match opened {
            Some(Ok(catalog)) => root.show(catalog, window, cx),
            Some(Err(err)) => root.problem = Some(format!("{err:#}").into()),
            None => {}
        }
        root
    }

    fn show(&mut self, catalog: Catalog, window: &mut Window, cx: &mut Context<Self>) {
        let gallery = cx.new(|cx| Gallery::new(catalog, window, cx));
        gallery.read(cx).focus_handle(cx).focus(window, cx);
        self.gallery = Some(gallery);
        cx.notify();
    }

    fn choose(&mut self, create: bool, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = ask_for_folder(create, cx);
        cx.spawn_in(window, async move |this, cx| {
            let dir = match picked_folder(chosen.await) {
                Ok(Some(dir)) => dir,
                Ok(None) => return,
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        this.problem = Some(format!("{err:#}").into());
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.opening = true;
                cx.notify();
            });
            let loaded = cx.background_spawn(async move { open_library(&dir, create) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.opening = false;
                match loaded {
                    Ok(catalog) => this.show(catalog, window, cx),
                    Err(err) => this.problem = Some(format!("{err:#}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn welcome(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let note = match (&self.problem, self.opening) {
            (_, true) => div().text_sm().text_color(paint(DIM)).child("Opening\u{2026}"),
            (Some(problem), false) => div().text_sm().text_color(paint(DANGER)).child(problem.clone()),
            (None, false) => div(),
        };
        div().size_full().flex().items_center().justify_center().bg(paint(BG)).text_color(paint(TEXT)).child(
            dialog(480.)
                .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Second Media Brain"))
                .child(div().text_sm().text_color(paint(DIM)).child(
                    "Images, GIFs, videos and saved posts, in folders, tags and boards. Open a library you \
                         have, or make a new one: an empty folder that the files you drop on the window are \
                         copied into.",
                ))
                .child(note)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.))
                        .child(button(
                            "open-library",
                            "Open a library\u{2026}",
                            true,
                            cx.listener(|this, _, window, cx| this.choose(false, window, cx)),
                        ))
                        .child(button(
                            "new-library",
                            "New library\u{2026}",
                            false,
                            cx.listener(|this, _, window, cx| this.choose(true, window, cx)),
                        )),
                )
                .child(div().text_xs().text_color(paint(FAINT)).child(
                    "A library is the folder that holds metadata and files, as the web app keeps it, or an \
                         older one with library.db.",
                )),
        )
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.gallery {
            Some(gallery) => div().size_full().child(gallery.clone()).into_any_element(),
            None => self.welcome(cx).into_any_element(),
        }
    }
}

pub(super) type FolderAnswer = oneshot::Receiver<anyhow::Result<Option<Vec<PathBuf>>>>;

/// The system's folder dialog, to open a library or to make one.
pub(super) fn ask_for_folder(create: bool, cx: &App) -> FolderAnswer {
    cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(if create { "Make the library here" } else { "Open library" }.into()),
    })
}

/// The folder chosen, or None when the dialog was cancelled.
pub(super) fn picked_folder(
    answer: Result<anyhow::Result<Option<Vec<PathBuf>>>, oneshot::Canceled>,
) -> anyhow::Result<Option<PathBuf>> {
    match answer {
        Ok(Ok(paths)) => Ok(paths.and_then(|mut paths| paths.pop())),
        Ok(Err(err)) => Err(err.context("the folder dialog didn't open")),
        Err(oneshot::Canceled) => Ok(None),
    }
}

/// Reads the library in `dir`, after making one there when `create`. Slow on a network share: keep it off the main
/// thread.
pub(super) fn open_library(dir: &Path, create: bool) -> anyhow::Result<Catalog> {
    let library = if create { store::create_library(dir)? } else { dir.to_path_buf() };
    catalog::load(&library, None)
}
