use std::{path::PathBuf, sync::Arc};

use futures::{StreamExt, channel::mpsc};
use gpui::{
    App, ClipboardItem, Context, Entity, FontWeight, Global, MouseButton, MouseDownEvent, SharedString, WeakEntity,
    Window, WindowHandle, div, prelude::*, px,
};
use second_media_brain::{
    api::{self, Ask, Destination, Ready, Server, Snapshot},
    catalog::Tile,
};

use super::{Gallery, Root, data_dir, theme::*};

/// The server the browser extension saves through, for the dialog that shows its address and token.
struct Bridge(Arc<Server>);

impl Global for Bridge {}

/// Starts answering the browser extension, for whichever library the window has open.
pub fn connect(window: WindowHandle<Root>, cx: &mut App) {
    let (asks, mut questions) = mpsc::unbounded();
    let server = Server::start(api::port(), &data_dir().join("extension-token"), asks);
    cx.set_global(Bridge(server));
    cx.spawn(async move |cx| {
        while let Some(ask) = questions.next().await {
            if window.update(cx, |root, window, cx| root.answer(ask, window, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

impl Root {
    pub(super) fn answer(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        match (ask, &self.gallery) {
            (Ask::Show, _) => window.activate_window(),
            (ask, Some(gallery)) => gallery.update(cx, |gallery, cx| gallery.answer(ask, cx)),
            // Dropping the question tells the server there is nothing to answer it with.
            (_, None) => {}
        }
    }
}

impl Gallery {
    pub(super) fn answer(&mut self, ask: Ask, cx: &mut Context<Self>) {
        // An answer only fails to arrive when the server stopped waiting for it.
        match ask {
            Ask::Library(answer) => {
                let _ = answer.send(Some(self.snapshot()));
            }
            Ask::Prepare(destination, answer) => {
                let _ = answer.send(self.prepare(destination, cx));
            }
            Ask::Added { root, tiles } => self.show_saved(root, tiles, cx),
            Ask::Show => {}
        }
    }

    fn snapshot(&self) -> Snapshot {
        let mut tags: Vec<String> = self.tags.iter().map(|(tag, _)| tag.clone()).collect();
        tags.sort_by_key(|tag| tag.to_lowercase());
        Snapshot { folders: self.folders.clone(), tags, appearance: self.appearance }
    }

    fn prepare(&mut self, destination: Destination, cx: &mut Context<Self>) -> Result<Ready, String> {
        let mut made = Vec::new();
        let store = &self.store;
        let resolved = destination.resolve(&self.folders, |name, parent| {
            let folder = store.create_folder(name, parent)?;
            made.push(folder.clone());
            Ok(folder)
        });
        if !made.is_empty() {
            self.folders.extend(made);
            self.refresh();
            cx.notify();
        }
        let resolved = resolved.map_err(|err| format!("Couldn't make the folder: {err:#}"))?;
        Ok(Ready {
            root: self.library_path(),
            folder: resolved.folder,
            known: self.known_media(),
            warnings: resolved.warnings,
        })
    }

    fn show_saved(&mut self, root: PathBuf, tiles: Vec<Tile>, cx: &mut Context<Self>) {
        // Saved into the library that was open before another replaced it.
        if root != self.library_path() || tiles.is_empty() {
            return;
        }
        self.status = match tiles.as_slice() {
            [only] => format!("Saved \u{201c}{}\u{201d} from the browser", only.name),
            many => format!("Saved {} from the browser", plural(many.len())),
        }
        .into();
        self.tiles.extend(tiles);
        self.refresh();
        if self.query.color.is_some() {
            self.index_colors(cx);
        }
        cx.notify();
    }

    pub(super) fn open_extension(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let gallery = cx.entity();
        self.dialog = Some(cx.new(|_| Connect::new(&gallery)).into());
        cx.notify();
    }
}

/// How to point the Second Media Brain extension for Chrome at the app: the address and token to put in its options.
pub struct Connect {
    gallery: WeakEntity<Gallery>,
}

impl Connect {
    fn new(gallery: &Entity<Gallery>) -> Self {
        Connect { gallery: gallery.downgrade() }
    }

    fn copy(&self, what: &str, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.tell(format!("Copied the {what}: paste it in the extension's options"), cx);
    }

    fn renew(&mut self, cx: &mut Context<Self>) {
        let Some(server) = server(cx) else { return };
        let message = match server.renew_token() {
            Ok(()) => "Made a new token: the extension needs it from now on".to_string(),
            Err(err) => format!("Couldn't make a new token: {err:#}"),
        };
        self.tell(message, cx);
        cx.notify();
    }

    fn tell(&self, message: String, cx: &mut Context<Self>) {
        if let Some(gallery) = self.gallery.upgrade() {
            gallery.update(cx, |gallery, cx| {
                gallery.status = message.into();
                cx.notify();
            });
        }
    }

    fn done(&mut self, cx: &mut Context<Self>) {
        if let Some(gallery) = self.gallery.upgrade() {
            gallery.update(cx, |gallery, cx| {
                gallery.dismiss(cx);
            });
        }
    }
}

fn server(cx: &App) -> Option<Arc<Server>> {
    cx.try_global::<Bridge>().map(|bridge| bridge.0.clone())
}

/// `smb_3f9a2c418b2…7be0`: enough to tell tokens apart, short enough to fit.
fn shortened(token: &str) -> String {
    let count = token.chars().count();
    if count <= 24 {
        return token.to_string();
    }
    let start: String = token.chars().take(15).collect();
    let end: String = token.chars().skip(count - 4).collect();
    format!("{start}\u{2026}{end}")
}

/// A heading, the value it names, and the buttons beside it.
fn field(label: &'static str, value: impl Into<SharedString>, buttons: Vec<gpui::AnyElement>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(paint(FAINT)).child(label))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(9.))
                        .py(px(4.))
                        .corner(6.)
                        .bg(paint(BG))
                        .border_1()
                        .border_color(paint(BORDER))
                        .text_sm()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(value.into()),
                )
                .children(buttons),
        )
}

impl Render for Connect {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let server = server(cx);
        let (url, token) = server.as_ref().map(|server| (server.url(), server.token())).unwrap_or_default();
        let (tone, state) = match server.as_ref().map(|server| server.problem()) {
            Some(None) => {
                (DIM, "Second Media Brain answers at this address while it is open, on this computer only.".to_string())
            }
            Some(Some(problem)) => (DANGER, problem.to_string()),
            None => (DANGER, "Second Media Brain isn't answering the extension.".to_string()),
        };
        let (copied_url, copied_token) = (url.clone(), token.clone());
        dialog(520.)
            .id("connect")
            .debug_selector(|| "extension-dialog".into())
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Browser extension"))
            .child(div().text_xs().text_color(paint(DIM)).child(
                "The Chrome extension saves pages, links, pictures and screenshots into the library open \
                 here, while Second Media Brain runs. In the extension's options, set:",
            ))
            .child(field(
                "SERVER URL",
                url,
                vec![
                    button(
                        "copy-url",
                        "Copy",
                        false,
                        cx.listener(move |this, _, _, cx| this.copy("server URL", copied_url.clone(), cx)),
                    )
                    .into_any_element(),
                ],
            ))
            .child(field(
                "API TOKEN",
                shortened(&token),
                vec![
                    button(
                        "copy-token",
                        "Copy",
                        false,
                        cx.listener(move |this, _, _, cx| this.copy("API token", copied_token.clone(), cx)),
                    )
                    .into_any_element(),
                    button("new-token", "New token", false, cx.listener(|this, _, _, cx| this.renew(cx)))
                        .into_any_element(),
                ],
            ))
            .child(div().text_xs().text_color(paint(tone)).child(state))
            .child(div().flex().flex_row().justify_end().child(button(
                "connect-done",
                "Done  (Esc)",
                false,
                cx.listener(|this, _, _, cx| this.done(cx)),
            )))
    }
}

#[cfg(test)]
mod tests {
    use super::shortened;

    #[test]
    fn a_long_token_shows_its_ends() {
        let token = format!("smb_{}", "0123456789abcdef".repeat(4));
        assert_eq!(shortened(&token), "smb_0123456789a\u{2026}cdef");
        assert_eq!(shortened("short"), "short");
    }
}
