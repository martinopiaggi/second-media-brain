use gpui::{
    AnyElement, Context, Entity, FontWeight, MouseButton, MouseDownEvent, ObjectFit, Subscription, WeakEntity, Window,
    div, img, prelude::*, px, relative,
};
use second_media_brain::{
    batch::{self, Change, Plan},
    catalog::field_text,
    thumbs::Level,
};

use super::{Gallery, root, theme::*, thumbs::Thumbs};

const PAGE: usize = 6;

struct Review {
    gallery: WeakEntity<Gallery>,
    thumbs: Entity<Thumbs>,
    _updates: Subscription,
    plan: Option<Plan>,
    page: usize,
    confirmed: bool,
}

impl Gallery {
    pub(super) fn review_changes(&mut self, undo: bool, cx: &mut Context<Self>) {
        let choose = (!undo).then(|| {
            cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Review changes JSON".into()),
            })
        });
        let library = self.library_path();
        cx.spawn(async move |this, cx| {
            let root = library.clone();
            let result = if let Some(choose) = choose {
                match root::picked_folder(choose.await) {
                    Ok(None) => return,
                    Ok(Some(file)) => cx.background_spawn(async move { batch::preview(&root, &file) }).await,
                    Err(err) => Err(err),
                }
            } else {
                cx.background_spawn(async move { batch::undo(&root, None) }).await
            };
            let _ = this.update(cx, |gallery, cx| {
                if gallery.store.root() != library || gallery.dialog.is_some() {
                    return;
                }
                match result {
                    Ok(plan) if plan.changes.is_empty() && !undo => gallery.status = "No changes needed".into(),
                    Ok(plan) => {
                        let thumbs = gallery.thumbs.clone();
                        let owner = cx.weak_entity();
                        gallery.dialog = Some(
                            cx.new(|cx| {
                                let updates = cx.observe(&thumbs, |_, _, cx| cx.notify());
                                let mut review = Review {
                                    gallery: owner,
                                    thumbs,
                                    _updates: updates,
                                    plan: Some(plan),
                                    page: 0,
                                    confirmed: false,
                                };
                                review.shuffle();
                                review
                            })
                            .into(),
                        );
                    }
                    Err(err) => gallery.status = format!("Couldn't review changes: {err:#}").into(),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Review {
    fn shuffle(&mut self) {
        if let Some(plan) = &mut self.plan {
            for i in (1..plan.changes.len()).rev() {
                if let Ok(n) = getrandom::u64() {
                    plan.changes.swap(i, n as usize % (i + 1));
                }
            }
        }
        self.page = 0;
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(plan) = self.plan.take() else { return };
        if !self.confirmed && !plan.report.warnings.is_empty() {
            self.plan = Some(plan);
            self.confirmed = true;
            cx.notify();
            return;
        }
        let count = plan.changes.len();
        let verb = if plan.undoing.is_some() { "Reverted" } else { "Saved" };
        let _ = self.gallery.update(cx, |gallery, cx| {
            let library = gallery.library_path();
            if library.canonicalize().ok().as_deref() != Some(plan.root()) {
                gallery.dismiss(cx);
                return;
            }
            gallery.saving_batch = true;
            cx.spawn(async move |this, cx| {
                let result = cx.background_spawn(async move { plan.commit() }).await;
                let _ = this.update(cx, |gallery, cx| {
                    gallery.saving_batch = false;
                    gallery.dismiss(cx);
                    gallery.reload_metadata(cx);
                    gallery.status = match result {
                        Ok(_) => format!("{verb} {count} changes"),
                        Err(err) => format!("Batch stopped: {err:#}"),
                    }
                    .into();
                    cx.notify();
                });
            })
            .detach();
        });
        cx.notify();
    }

    fn card(&self, change: &Change, cx: &Context<Self>) -> AnyElement {
        let image = self.thumbs.read(cx).picture(&change.id).cloned();
        let mut keys: Vec<_> = change.before.keys().chain(change.after.keys()).collect();
        keys.sort();
        keys.dedup();
        let diff = keys.into_iter().map(|key| {
            let display = |value: Option<&serde_json::Value>| value.map(field_text).unwrap_or_else(|| "—".to_owned());
            let mut rows = vec![];
            if key == "fields" {
                let before = change.before.get(key).and_then(|v| v.as_object());
                let after = change.after.get(key).and_then(|v| v.as_object());
                let names: std::collections::BTreeSet<_> =
                    [before, after].into_iter().flatten().flat_map(|m| m.keys()).collect();
                for name in names {
                    let old = before.and_then(|m| m.get(name));
                    let new = after.and_then(|m| m.get(name));
                    if old != new {
                        rows.push(format!("{name}: {} → {}", display(old), display(new)));
                    }
                }
            } else {
                rows.push(format!("{key}: {} → {}", display(change.before.get(key)), display(change.after.get(key))));
            }
            div().text_sm().text_color(paint(ROW)).child(rows.join("\n"))
        });
        div()
            .flex()
            .flex_none()
            .gap(px(14.))
            .p(px(9.))
            .corner(9.)
            .bg(fade(TEXT, 0.04))
            .child(
                div()
                    .w(px(156.))
                    .h(px(120.))
                    .flex_none()
                    .bg(paint(STAGE))
                    .corner(6.)
                    .children(image.map(|img_data| img(img_data).size_full().object_fit(ObjectFit::Contain))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(div().text_xs().text_color(paint(DIM)).truncate().child(change.file.clone()))
                    .children(diff),
            )
            .into_any_element()
    }
}

impl Render for Review {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(plan) = &self.plan else {
            return dialog(400.).child("Saving and checking changes…").into_any_element();
        };
        let report = &plan.report;
        let pages = plan.changes.len().div_ceil(PAGE).max(1);
        let visible = plan.changes.iter().skip(self.page * PAGE).take(PAGE);
        if let Some(gallery) = self.gallery.upgrade() {
            self.thumbs.update(cx, |thumbs, cx| {
                thumbs.warm(
                    visible.clone().filter_map(|change| gallery.read(cx).tile(&change.id).map(|t| (t, Level::Small))),
                );
            });
        }
        let undo = plan.undoing.is_some();
        let label = if undo {
            "Undo batch"
        } else if self.confirmed {
            "Apply despite warnings"
        } else {
            "Apply"
        };
        dialog(760.)
            .id("batch-review")
            .max_h(relative(0.90))
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(if undo {
                "Undo last batch"
            } else {
                "Review changes"
            }))
            .child(div().text_sm().text_color(paint(ROW)).child(if let Some(id) = &plan.undoing {
                format!("{} records to restore  ·  Batch {id}", report.changes)
            } else {
                format!(
                    "{} of {} records change  ·  {} captions  ·  {} terms ({} new)",
                    report.changes, report.matched, report.captions, report.terms, report.new_terms
                )
            }))
            .children(
                report
                    .warnings
                    .iter()
                    .map(|warning| div().text_sm().text_color(paint(ACCENT_TEXT)).child(warning.clone())),
            )
            .child(
                div()
                    .id(("batch-cards", self.page))
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(8.))
                    .children(visible.map(|change| self.card(change, cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .when(pages > 1, |row| {
                        row.child(button(
                            "batch-shuffle",
                            "New sample",
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.shuffle();
                                cx.notify();
                            }),
                        ))
                        .child(button(
                            "batch-next",
                            format!("Next · {}/{}", self.page + 1, pages),
                            false,
                            cx.listener(move |this, _, _, cx| {
                                this.page = (this.page + 1) % pages;
                                cx.notify();
                            }),
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        button(
                            "batch-discard",
                            "Discard",
                            false,
                            cx.listener(|this, _, _, cx| {
                                let _ = this.gallery.update(cx, |gallery, cx| gallery.dismiss(cx));
                            }),
                        )
                        .debug_selector(|| "batch-discard".into()),
                    )
                    .child(
                        button("batch-apply", label, true, cx.listener(|this, _, _, cx| this.apply(cx)))
                            .debug_selector(|| "batch-apply".into()),
                    ),
            )
            .into_any_element()
    }
}
