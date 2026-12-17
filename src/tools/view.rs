//! Drawing the Image tools window and handling its pointer and keys.

use super::*;
use crate::art::Drawing;
use crate::editor::icons;
use crate::imaging::codec::{Format, human_size};
use crate::ui;
use gpui_kit::component::input::Input;
use gpui_kit::component::spinner::Spinner;
use crate::ui::Switch;
use gpui_kit::component::Disableable;
use gpui_kit::{
    AnyElement, ClickEvent, Div, ExternalPaths, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ScrollEvent,
    SharedString, Stateful, canvas, div, img, rgb,
};

/// The source format by file extension (for which settings apply before decoding).
fn source_of(path: &Path) -> imaging::decode::Source {
    use imaging::decode::Source;
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Source::Jpg,
        "webp" => Source::Webp,
        "tif" | "tiff" => Source::Tiff,
        "heic" | "heif" => Source::Heic,
        "png" => Source::Png,
        _ => Source::Other,
    }
}

/// The file's format by its extension ("PNG", "JPG", "HEIC").
fn source_label(path: &Path) -> String {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "JPG".into(),
        "tif" | "tiff" => "TIFF".into(),
        "heic" | "heif" => "HEIC".into(),
        "webp" => "WebP".into(),
        "" => "Picture".into(),
        e => e.to_ascii_uppercase(),
    }
}

/// " 256 × 256" when the conversion changed the size (an icon), else nothing.
fn resized_note(o: &convert::Outcome) -> String {
    if o.resized { format!(" {} × {}", o.size.0, o.size.1) } else { String::new() }
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// Fits `(w, h)` inside the box `(bw, bh)` with `pad`, centered: (x, y, w, h).
fn fit_in(w: f32, h: f32, bw: f32, bh: f32, pad: f32) -> (f32, f32, f32, f32) {
    let (aw, ah) = ((bw - 2.0 * pad).max(1.0), (bh - 2.0 * pad).max(1.0));
    let k = (aw / w.max(1.0)).min(ah / h.max(1.0));
    let (fw, fh) = (w * k, h * k);
    ((bw - fw) / 2.0, (bh - fh) / 2.0, fw, fh)
}

impl Tools {
    // ---------- pointer ----------

    fn stage_point(&self, ev_x: Pixels, ev_y: Pixels) -> (f32, f32) {
        let b = self.stage.get();
        (f32::from(ev_x) - f32::from(b.origin.x), f32::from(ev_y) - f32::from(b.origin.y))
    }

    /// The cutout preview's rectangle on the stage, and the full-size picture it shows.
    fn cut_rect(&self) -> Option<((f32, f32, f32, f32), (u32, u32))> {
        let it = self.selected()?;
        let (_, _, dims) = self.preview.as_ref().filter(|p| p.0 == it.id)?;
        let b = self.stage.get();
        Some((fit_in(dims.0 as f32, dims.1 as f32, f32::from(b.size.width), f32::from(b.size.height), ui::S6), it.dims))
    }

    /// The small cutout preview shows before and after (no brush, not enlarged).
    fn splitting(&self) -> bool {
        !self.big && self.brush.is_none()
    }

    fn to_image(&self, sx: f32, sy: f32) -> Option<(f32, f32)> {
        let ((x, y, w, h), (iw, ih)) = self.cut_rect()?;
        Some(((sx - x) / w * iw as f32, (sy - y) / h * ih as f32))
    }

    fn on_stage_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let (sx, sy) = self.stage_point(ev.position.x, ev.position.y);
        match self.mode {
            Mode::Compress | Mode::Convert => {
                let w = f32::from(self.stage.get().size.width).max(1.0);
                self.reveal = (sx / w).clamp(0.0, 1.0);
                cx.notify();
            }
            Mode::Cutout if self.splitting() => {
                let w = f32::from(self.stage.get().size.width).max(1.0);
                self.reveal = (sx / w).clamp(0.0, 1.0);
                cx.notify();
            }
            Mode::Cutout => {
                let ready = self.selected().is_some_and(|i| matches!(i.cut, Cut::Ready(_)));
                if let (Some(brush), true, Some(p)) = (self.brush, ready, self.to_image(sx, sy)) {
                    self.stroke = Some(refine::Stroke { brush, points: vec![p], radius: self.prefs.brush_size / 2.0, hardness: self.prefs.brush_hardness });
                    self.request_preview(cx);
                }
            }
            Mode::Pdf => {}
        }
    }

    fn on_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(k) = self.slider_drag {
            if ev.pressed_button == Some(MouseButton::Left) {
                self.slider_to(k, ev.position.x, cx);
            } else {
                self.slider_drag = None;
            }
            return;
        }
        if let Some((id, _)) = self.drag_page {
            self.drag_page = Some((id, f32::from(ev.position.y)));
            cx.notify();
            return;
        }
        let (sx, sy) = self.stage_point(ev.position.x, ev.position.y);
        match self.mode {
            Mode::Compress | Mode::Convert if ev.pressed_button == Some(MouseButton::Left) && self.stage.get().contains(&ev.position) => {
                let w = f32::from(self.stage.get().size.width).max(1.0);
                self.reveal = (sx / w).clamp(0.0, 1.0);
                cx.notify();
            }
            Mode::Cutout if self.splitting() => {
                if ev.pressed_button == Some(MouseButton::Left) && self.stage.get().contains(&ev.position) {
                    let w = f32::from(self.stage.get().size.width).max(1.0);
                    self.reveal = (sx / w).clamp(0.0, 1.0);
                    cx.notify();
                }
            }
            Mode::Cutout => {
                if self.stroke.is_some()
                    && let Some(p) = self.to_image(sx, sy)
                {
                    let min = (self.prefs.brush_size / 8.0).max(1.0);
                    if let Some(s) = &mut self.stroke
                        && s.points.last().is_none_or(|q| ((q.0 - p.0).powi(2) + (q.1 - p.1).powi(2)).sqrt() >= min)
                    {
                        s.points.push(p);
                        self.request_preview(cx);
                    }
                }
                if self.brush.is_some() {
                    cx.notify(); // the brush ring follows the pointer
                }
            }
            _ => {}
        }
    }

    fn on_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.slider_drag = None;
        if self.stroke.is_some() {
            self.finish_stroke(cx);
        }
        if let Some((id, y)) = self.drag_page.take() {
            let rows = self.list_rows.borrow().clone();
            let to = rows.iter().filter(|(rid, b)| *rid != id && f32::from(b.origin.y) + f32::from(b.size.height) / 2.0 < y).count();
            self.move_page(id, to, cx);
        }
        cx.notify();
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.mode, Mode::Compress | Mode::Convert) || !self.big {
            return;
        }
        let d = ev.delta.pixel_delta(window.line_height());
        let k = window.scale_factor();
        self.pan.0 -= f32::from(d.x) * k;
        self.pan.1 -= f32::from(d.y) * k;
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let (cmd, shift) = (ks.modifiers.platform, ks.modifiers.shift);
        // In a text field (title, custom size) Backspace and the arrows edit the text; they
        // must not remove or reselect a picture. ⌘ shortcuts still work.
        if !cmd && ui::typing(window) {
            return;
        }
        match ks.key.as_str() {
            "v" if cmd => self.paste(cx),
            "o" if cmd => self.choose_files(cx),
            "z" if cmd && shift && self.mode == Mode::Cutout => self.redo_stroke(cx),
            "z" if cmd && self.mode == Mode::Cutout => self.undo_stroke(cx),
            "s" if cmd => match self.mode {
                Mode::Pdf => self.save_pdf(cx),
                _ => self.save_all(cx),
            },
            "backspace" | "delete" => {
                if let Some(id) = self.sel {
                    self.remove_item(id, cx);
                }
            }
            "up" | "down" | "left" | "right" => {
                let k = self.sel.and_then(|id| self.items.iter().position(|i| i.id == id));
                let next = match (k, ks.key.as_str()) {
                    (Some(k), "up" | "left") => k.checked_sub(1),
                    (Some(k), _) => (k + 1 < self.items.len()).then_some(k + 1),
                    (None, _) => (!self.items.is_empty()).then_some(0),
                };
                if let Some(n) = next {
                    let id = self.items[n].id;
                    self.select(id, cx);
                }
            }
            "escape" => {
                self.enlarge(false, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    // ---------- pieces ----------

    fn slider(&self, k: Knob, label: &str, value: String, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let (min, max, _) = k.range();
        let store = self.slider_bounds.clone();
        let el = ui::slider(("tool-slider", k as usize), label.to_string(), value, (self.knob_get(k) - min) / (max - min), self.slider_drag == Some(k), move |b| {
            store.borrow_mut().insert(k, b);
        });
        if !enabled {
            return el.opacity(0.4).cursor_default();
        }
        el.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |t, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                t.slider_drag = Some(k);
                t.slider_to(k, ev.position.x, cx);
            }),
        )
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let n = self.items.len();
        let mode = self.mode.label();
        let title = match (self.selected().filter(|_| self.big), n) {
            // The larger preview is about one picture.
            (Some(it), 1) => ui::page_title(mode, it.name.clone()),
            (Some(it), n) => ui::page_title(format!("{mode} · {} of {n}", self.items.iter().position(|i| i.id == it.id).unwrap_or(0) + 1), it.name.clone()),
            (None, 0) => ui::page_title("Image tools", mode),
            (None, n) => ui::page_title("Image tools", format!("{mode} · {}", plural(n, "picture"))),
        };
        let back = ui::disc_button("tools-back", icons::back_arrow(), self.back_tip(cx), cx).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.back(cx)));
        let add = ui::secondary_button("add").label("Add pictures").tooltip("Add pictures  ⌘O").on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.choose_files(cx)));
        // The PDF is one file: its Save is on the hero.
        // Background removal has nothing to save until a model is picked and there.
        let ready = n > 0 && (self.mode != Mode::Cutout || self.prefs.engine.ready());
        let all = (self.mode != Mode::Pdf).then(|| {
            ui::primary_button("save-all").h(px(tk::BUTTON_M)).label("Save all").tooltip("Save every result into a folder  ⌘S").disabled(!ready).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.save_all(cx)))
        });
        // With the batch out of sight, how its work is going (and Cancel) is up here.
        let running = (self.big && self.batch.is_some()).then(|| self.progress(cx)).flatten();
        ui::page_header(div().flex().min_w_0().items_center().gap(px(ui::S3)).child(back).child(title), div().flex().items_center().gap(px(ui::S4)).children(running).child(add).children(all))
    }

    /// The larger preview: it fills the page beside the settings, which keep the page's height
    /// too. Under it, the batch to pick from and the selected picture's actions.
    fn big_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        const THUMB: f32 = 52.0;
        let strip = (self.items.len() > 1).then(|| {
            div().id("strip").flex_1().min_w_0().flex().gap(px(ui::S1)).p(px(ui::S1)).m(px(-ui::S1)).overflow_x_scroll().track_scroll(&self.strip).children(self.items.iter().map(|it| {
                let id = it.id;
                let picture = div().size_full().rounded(px(ui::SWATCH_FILL_R)).when(it.thumb.is_none(), |d| d.bg(rgb(tk::card()))).children(it.thumb.clone().map(|t| ui::image_cover(t, ui::SWATCH_FILL_R).into_any_element()));
                ui::swatch(("strip", id as usize), self.sel == Some(id), picture)
                    .size(px(THUMB))
                    .flex_none()
                    .tooltip(crate::tip_owned(it.name.clone()))
                    .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.select(id, cx)))
            }))
        });
        let actions = div().flex_none().ml_auto().flex().items_center().gap(px(ui::S2 + 2.0)).children(self.hero_actions(cx));
        div()
            .flex_1()
            .min_w_0()
            .mx(px(tk::PAGE_X))
            .my(px(ui::S6))
            .p(px(ui::S5))
            .rounded(px(tk::R_PANEL))
            .bg(rgb(tk::hero()))
            .flex()
            .flex_col()
            .gap(px(ui::S4))
            .child(self.stage(window, cx).flex_1().min_h_0())
            .child(div().flex_none().flex().items_center().gap(px(ui::S5)).children(strip).child(actions))
    }

    /// The preview, what this page promises with the selected picture's actions, and the four
    /// tools.
    fn hero(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let vp = window.viewport_size();
        let hero_w = f32::from(vp.width) - crate::nav::width(window) - 2.0 * tk::PAGE_X;
        let vh = f32::from(vp.height);
        let hero_h = (vh * 0.34).clamp(296.0, 440.0);
        let hero = ui::hero().h(px(hero_h)).pl(px(ui::HERO_PAD)).gap(px(ui::S7));
        let side = hero_h - 2.0 * ui::HERO_PAD;
        // As many tiles as leave the preview its room; the rest scroll, the next one peeking.
        const TEXT: f32 = 226.0;
        let tile = ui::TILE_W + ui::S4;
        let spare = hero_w - ui::HERO_PAD - 2.0 * ui::S7 - TEXT;
        let tiles_w = [4.0 * tile - ui::S4 + ui::HERO_PAD, 3.0 * tile + 36.0, 2.0 * tile + 36.0].into_iter().find(|t| spare - t >= 280.0).unwrap_or(tile + 60.0);
        let stage_w = (spare - tiles_w).min(side * 1.6);
        let tiles = Mode::ALL.into_iter().enumerate().map(|(i, m)| {
            let (title, art) = match m {
                Mode::Compress => ("Compress", Drawing::Compress),
                Mode::Cutout => ("Remove\nbackground", Drawing::Cutout),
                Mode::Convert => ("Convert", Drawing::Convert),
                Mode::Pdf => ("Merge into\none PDF", Drawing::Pdf),
            };
            ui::tile(("tool", i), i + 1, title, art, self.mode == m).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set_mode(m, cx)))
        });
        let row = ui::tiles("tool-tiles", tiles_w, tiles).flex_1().min_w_0().track_scroll(&self.tiles);
        let text = div()
            .w(px(TEXT))
            .flex_none()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(ui::S3))
            .child(ui::hero_eyebrow("Everything happens on this Mac").text_size(px(tk::T14)))
            .child(ui::headline("Originals are\nnever changed", tk::T32))
            .child(div().pt(px(ui::S1)).flex().flex_col().items_start().gap(px(ui::S2 + 2.0)).children(self.hero_actions(cx)));
        hero.child(self.stage(window, cx).w(px(stage_w)).h(px(side)).flex_none()).child(text).child(row)
    }

    /// What can be done with the selected picture (or first, adding one).
    fn hero_actions(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(it) = self.selected() else {
            return vec![ui::primary_button("choose").label("Choose pictures").on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.choose_files(cx))).into_any_element()];
        };
        let (id, ready) = (it.id, self.result_ready(it));
        if self.mode == Mode::Pdf {
            return vec![ui::primary_button("save-pdf").label("Save PDF").tooltip("Save PDF  ⌘S").disabled(self.pdf_job.is_some()).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.save_pdf(cx))).into_any_element()];
        }
        let label = match (self.mode, &it.compressed) {
            (Mode::Cutout, _) => format!("Save as {}", self.prefs.cut_format.label()),
            (Mode::Convert, _) => format!("Save as {}", self.prefs.convert.target.label()),
            _ => "Save the smaller one".into(),
        };
        let save = ui::primary_button("save-one").label(label).tooltip("Save next to the original").disabled(!ready).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.save_item(id, None, cx)));
        let second = if self.mode == Mode::Cutout {
            let label = if self.return_to.is_some() { "Add to the editor" } else { "Open in the editor" };
            ui::hero_button("edit-one", cx).label(label).disabled(!ready).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.send_cutout(id, false, cx)))
        } else {
            ui::hero_button("copy-one", cx).label("Copy").disabled(!ready).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.copy_item(id, cx)))
        };
        vec![save.into_any_element(), second.into_any_element()]
    }

    /// The selected mode has a finished result for this picture.
    fn result_ready(&self, it: &Item) -> bool {
        match self.mode {
            Mode::Compress => matches!(it.compressed, Job::Done(..)),
            Mode::Convert => matches!(&it.converted, Job::Done(_, o) if !o.already),
            Mode::Cutout => matches!(it.cut, Cut::Ready(_)),
            Mode::Pdf => false,
        }
    }

    /// The preview: before and after, the brush's canvas, or the PDF's page.
    fn stage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let store = self.stage.clone();
        let body = if self.items.is_empty() {
            self.drop_hint().into_any_element()
        } else {
            match self.mode {
                Mode::Compress | Mode::Convert => self.compare_stage(window),
                Mode::Cutout => self.cutout_stage(window, cx),
                Mode::Pdf => self.pdf_stage(cx),
            }
        };
        let splits = match self.mode {
            Mode::Compress | Mode::Convert => self.compare.as_ref().is_some_and(|c| c.mode == self.mode),
            Mode::Cutout => self.splitting() && self.selected().is_some_and(|i| matches!(i.cut, Cut::Ready(_))),
            Mode::Pdf => false,
        };
        let cursor = match (self.mode == Mode::Cutout && self.brush.is_some(), splits) {
            (true, _) => gpui_kit::CursorStyle::Crosshair,
            (_, true) => gpui_kit::CursorStyle::ResizeLeftRight,
            _ => gpui_kit::CursorStyle::Arrow,
        };
        let size = (!self.items.is_empty()).then(|| {
            let (icon, tip) = if self.big { (icons::collapse(), "Smaller preview  esc") } else { (icons::expand(), "Larger preview") };
            // A press on it isn't one on the picture (that would move the line, or paint).
            let place = div().absolute().bottom(px(ui::S2 + 2.0)).right(px(ui::S2 + 2.0)).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            place.child(ui::image_button(
                "stage-size",
                icon,
                tip,
                ui::OnImage::Dark,
                false,
                cx.listener(|t, _: &ClickEvent, _, cx| t.enlarge(!t.big, cx)),
                cx,
            ))
        });
        div()
            .id("stage")
            .relative()
            .rounded(px(tk::R_TILE))
            .bg(rgb(tk::void()))
            .overflow_hidden()
            .cursor(cursor)
            .child(
                canvas(
                    move |b, window, _| {
                        // What's inside is placed by this size: draw it again when it changed.
                        if store.replace(b).size != b.size {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(body)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_stage_down))
            .on_scroll(cx.listener(Self::on_scroll))
            .children(size)
    }

    fn drop_hint(&self) -> Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(ui::S3))
            .p(px(ui::S4))
            .child(icons::merge().size(px(28.)).text_color(rgb(tk::accent())))
            .child(div().text_center().text_size(px(tk::T14)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).child("Before and after show here"))
    }

    /// A short line in the middle of the preview, with a spinner while something runs.
    fn stage_note(text: impl Into<SharedString>, busy: bool) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(ui::S3))
            .p(px(ui::S4))
            .children(busy.then(|| Spinner::new().color(gpui_kit::Hsla::from(rgb(tk::text_soft())))))
            .child(ui::hint(text).text_center())
            .into_any_element()
    }

    /// The line between before and after, at `x`, with its handle in the middle.
    fn split_line(x: f32, y: f32, h: f32) -> [Div; 2] {
        const HANDLE: f32 = 32.0;
        [
            div().absolute().left(px(x - 1.0)).top(px(y)).w(px(2.)).h(px(h)).bg(rgb(tk::WHITE)),
            div()
                .absolute()
                .left(px(x - HANDLE / 2.0))
                .top(px(y + h / 2.0 - HANDLE / 2.0))
                .size(px(HANDLE))
                .rounded_full()
                .bg(rgb(tk::WHITE))
                .shadow(ui::contact_shadow())
                .flex()
                .items_center()
                .justify_center()
                .child(icons::compare().size(px(tk::ICON_SM)).text_color(rgb(tk::INK))),
        ]
    }

    /// "Before" and "After" over the preview's top corners.
    fn split_labels(before: String, after: String) -> [Div; 2] {
        let label = |text: String| div().h(px(22.)).px(px(ui::S2 + 1.0)).flex().items_center().rounded_full().bg(tk::scrim(0.72)).text_size(px(tk::T11)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::WHITE)).child(text);
        [div().absolute().top(px(ui::S2 + 2.0)).left(px(ui::S2 + 2.0)).child(label(before)), div().absolute().top(px(ui::S2 + 2.0)).right(px(ui::S2 + 2.0)).child(label(after))]
    }

    /// Two pictures of the same shape filling the preview, split at `reveal`.
    fn split_fill(&self, before: Arc<RenderImage>, after: Arc<RenderImage>, labels: (String, String)) -> Div {
        let b = self.stage.get();
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        let x = self.reveal * w;
        let fill = |i: Arc<RenderImage>| img(i).absolute().top_0().w(px(w)).h(px(h)).rounded(px(tk::R_TILE)).object_fit(ObjectFit::Cover);
        div()
            .size_full()
            .relative()
            .child(fill(before).left_0())
            .child(div().absolute().left(px(x)).top_0().bottom_0().right_0().overflow_hidden().child(fill(after).left(px(-x))))
            .children(Self::split_line(x, 0.0, h))
            .children(Self::split_labels(labels.0, labels.1))
    }

    fn compare_stage(&mut self, window: &Window) -> AnyElement {
        let Some(it) = self.selected() else { return self.drop_hint().into_any_element() };
        // What's shown depends on the mode: the compression or the conversion of this picture.
        let (rev, status, waiting, before_label, after_label): (Option<u64>, Option<String>, &str, String, String) = match self.mode {
            Mode::Convert => {
                let before = format!("{} · {}", source_label(&it.path), human_size(it.bytes));
                match &it.converted {
                    Job::Done(r, o) if o.already => (Some(*r), Some(format!("Already {}: nothing to convert.", o.target.label())), "", before, "Kept as it is".into()),
                    Job::Done(r, o) => (Some(*r), None, "", before, format!("{}{} · {}", o.target.label(), resized_note(o), human_size(o.after))),
                    Job::Failed(r, e) => (Some(*r), Some(format!("This picture couldn't be converted: {e}")), "", before, "After".into()),
                    j => (j.rev(), None, "Converting…", before, "After".into()),
                }
            }
            _ => match &it.compressed {
                Job::Done(r, o) if o.already_optimized => (Some(*r), Some("Already optimized: the original is kept as it is.".into()), "", format!("Before · {}", human_size(it.bytes)), "Kept as it is".into()),
                Job::Done(r, o) => (Some(*r), None, "", format!("Before · {}", human_size(o.before)), format!("After · {}", human_size(o.after))),
                Job::Failed(r, _) => (Some(*r), Some("This picture couldn't be compressed.".into()), "", "Before".into(), "After".into()),
                j => (j.rev(), None, "Compressing…", "Before".into(), "After".into()),
            },
        };
        let mode = self.mode;
        let Some(c) = self.compare.as_ref().filter(|c| c.mode == mode && c.id == it.id && Some(c.rev) == rev) else {
            let busy = status.is_none();
            return Self::stage_note(status.unwrap_or_else(|| waiting.to_string()), busy);
        };
        // Small: the whole picture. Big: one picture pixel per screen pixel, so the two can be
        // told apart.
        if !self.big {
            let key = (mode, c.id, c.rev, 0, 0, 0, 0);
            let pair = match &self.compare_view {
                Some((k, b, a)) if *k == key => (b.clone(), a.clone()),
                _ => {
                    let small = |i: &RgbaImage| crate::canvas_preview::to_render_image(imaging::resize::proxy(i, 1000));
                    let (b, a) = (small(&c.before), small(&c.after));
                    if let Some((_, ob, oa)) = self.compare_view.replace((key, b.clone(), a.clone())) {
                        self.stale.push(ob);
                        self.stale.push(oa);
                    }
                    (b, a)
                }
            };
            return self.split_fill(pair.0, pair.1, (before_label, after_label)).into_any_element();
        }
        // 100%: one picture pixel per screen pixel, centered, moved with the scroll wheel.
        let b = self.stage.get();
        let k = window.scale_factor();
        let (sw, sh) = (f32::from(b.size.width), f32::from(b.size.height));
        let (iw, ih) = c.before.dimensions();
        let (cw, ch) = (((sw * k) as u32).min(iw).max(1), ((sh * k) as u32).min(ih).max(1));
        let max_x = (iw - cw) as f32 / 2.0;
        let max_y = (ih - ch) as f32 / 2.0;
        self.pan = (self.pan.0.clamp(-max_x, max_x), self.pan.1.clamp(-max_y, max_y));
        let x0 = (max_x + self.pan.0).round() as u32;
        let y0 = (max_y + self.pan.1).round() as u32;
        let crop = |src: &RgbaImage| {
            let (aw, ah) = src.dimensions();
            // The result may be smaller (max dimension): show it at the same place, scaled.
            let fx = aw as f32 / iw as f32;
            let fy = ah as f32 / ih as f32;
            let r = image::imageops::crop_imm(src, (x0 as f32 * fx) as u32, (y0 as f32 * fy) as u32, ((cw as f32 * fx) as u32).max(1), ((ch as f32 * fy) as u32).max(1)).to_image();
            crate::canvas_preview::to_render_image(r)
        };
        let key = (mode, c.id, c.rev, x0, y0, cw, ch);
        let (before, after) = match &self.compare_view {
            Some((k, b, a)) if *k == key => (b.clone(), a.clone()),
            _ => {
                let (b, a) = (crop(&c.before), crop(&c.after));
                if let Some((_, ob, oa)) = self.compare_view.replace((key, b.clone(), a.clone())) {
                    self.stale.push(ob);
                    self.stale.push(oa);
                }
                (b, a)
            }
        };
        let (dw, dh) = (cw as f32 / k, ch as f32 / k);
        let (ox, oy) = ((sw - dw) / 2.0, (sh - dh) / 2.0);
        let line = (self.reveal * sw).clamp(ox, ox + dw);
        // Where the picture reaches the preview's edges it has its corners.
        let corner = px(if dw + 1.0 >= sw || dh + 1.0 >= sh { tk::R_TILE } else { 0.0 });
        let note = div().h(px(24.)).px(px(ui::S2 + 2.0)).flex().items_center().rounded_full().bg(tk::scrim(0.72)).text_size(px(tk::T11)).text_color(rgb(tk::WHITE));
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .child(img(before).absolute().left(px(ox)).top(px(oy)).w(px(dw)).h(px(dh)).rounded(corner).object_fit(ObjectFit::Fill))
            .child(div().absolute().left(px(line)).top(px(oy)).w(px((ox + dw - line).max(0.0))).h(px(dh)).overflow_hidden().child(img(after).absolute().left(px(ox - line)).top_0().w(px(dw)).h(px(dh)).rounded(corner).object_fit(ObjectFit::Fill)))
            .children(Self::split_line(line, oy, dh))
            .children(Self::split_labels(before_label, after_label))
            .child(div().absolute().bottom(px(ui::S3)).left_0().right_0().flex().justify_center().child(note.child(status.unwrap_or_else(|| "100% · drag to compare · scroll to look around".into()))))
            .into_any_element()
    }

    fn cutout_stage(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let _ = cx;
        let Some(it) = self.selected() else { return self.drop_hint().into_any_element() };
        if !self.prefs.engine.ready() {
            return Self::stage_note("Download a model once on the right, or pick Apple Vision. Everything runs on this Mac.", false);
        }
        match &it.cut {
            Cut::Failed(e) => return Self::stage_note(format!("Couldn't remove the background: {e}"), false),
            Cut::Idle | Cut::Running => return Self::stage_note("Finding the subject…", true),
            Cut::Ready(_) => {}
        }
        let Some((_, image, _)) = self.preview.as_ref().filter(|p| p.0 == it.id) else { return Self::stage_note("Preparing the preview…", true) };
        // Small and not painting: before and after, like the other tools.
        if !self.big && self.brush.is_none() && let Some(before) = it.thumb.clone() {
            return self.split_fill(before, image.clone(), ("Before".into(), "After".into())).into_any_element();
        }
        let Some(((x, y, w, h), (iw, _))) = self.cut_rect() else { return Self::stage_note("", true) };
        let mut stage = div().size_full().relative().child(img(image.clone()).absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).rounded(px(tk::R_CONTROL)).object_fit(ObjectFit::Fill));
        // The brush ring under the pointer.
        if self.brush.is_some() {
            let m = window.mouse_position();
            let (sx, sy) = self.stage_point(m.x, m.y);
            let r = self.prefs.brush_size / 2.0 * w / iw.max(1) as f32;
            if sx >= x && sx <= x + w && sy >= y && sy <= y + h {
                stage = stage.child(div().absolute().left(px(sx - r)).top(px(sy - r)).size(px(2.0 * r)).rounded_full().border_2().border_color(rgb(tk::WHITE)).shadow(ui::float_shadow()));
            }
        }
        if let Cut::Ready(d) = &it.cut
            && d.low_confidence
        {
            stage = stage.child(div().absolute().top(px(ui::S4)).left_0().right_0().flex().justify_center().child(ui::toast_pill().child(div().size(px(8.)).rounded_full().bg(rgb(tk::warning()))).child(bgremove::LOW_CONFIDENCE_NOTE)));
        }
        stage.into_any_element()
    }

    fn pdf_stage(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let _ = cx;
        let Some(it) = self.selected() else { return self.drop_hint().into_any_element() };
        let Some(thumb) = it.proxy.as_ref() else { return div().size_full().flex().items_center().justify_center().child(Spinner::new().color(gpui_kit::Hsla::from(rgb(tk::text_soft())))).into_any_element() };
        let b = self.stage.get();
        let at = pdf::place(&self.prefs.pdf, it.dims.0.max(1), it.dims.1.max(1));
        let (px0, py0, pw, ph) = fit_in(at.page.0, at.page.1, f32::from(b.size.width), f32::from(b.size.height) - 28.0, ui::S4);
        let k = pw / at.page.0;
        // PDF origin is bottom-left; the screen's is top-left.
        let to_screen = |(x, y, w, h): (f32, f32, f32, f32)| (x * k, (at.page.1 - y - h) * k, w * k, h * k);
        let (ix, iy, iw, ih) = to_screen(at.image);
        let (cx0, cy0, cw, ch) = to_screen(at.clip);
        let page_no = self.items.iter().position(|i| i.id == it.id).unwrap_or(0) + 1;
        let image = match &self.page_view {
            Some((pid, img)) if *pid == it.id => img.clone(),
            _ => {
                let img = crate::canvas_preview::to_render_image((**thumb).clone());
                if let Some((_, old)) = self.page_view.replace((it.id, img.clone())) {
                    self.stale.push(old);
                }
                img
            }
        };
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .absolute()
                    .left(px(px0))
                    .top(px(py0))
                    .w(px(pw))
                    .h(px(ph))
                    .bg(rgb(tk::WHITE))
                    .shadow(ui::float_shadow())
                    .child(div().absolute().left(px(cx0)).top(px(cy0)).w(px(cw)).h(px(ch)).overflow_hidden().child(img(image).absolute().left(px(ix - cx0)).top(px(iy - cy0)).w(px(iw)).h(px(ih)).object_fit(ObjectFit::Fill)))
                    .when(self.prefs.pdf.page_numbers, |d| d.child(div().absolute().bottom(px(4.0_f32.max(self.prefs.pdf.margin_mm * pdf::MM * k / 2.0 - 6.0))).left_0().right_0().flex().justify_center().text_size(px(9.0 * k.max(0.6))).text_color(gpui_kit::rgb(0x737373)).child(format!("{page_no}")))),
            )
            .child(div().absolute().bottom(px(ui::S2 + 2.0)).left_0().right_0().flex().justify_center().child(ui::hint(format!("Page {page_no} of {} · {:.0} × {:.0} pt", self.items.len(), at.page.0, at.page.1))))
            .into_any_element()
    }

    // ---------- side panel ----------

    fn compress_settings(&self, cx: &mut Context<Self>) -> Div {
        let s = self.prefs.compress;
        let target = self.selected().map(|i| s.format_for(source_of(&i.path))).unwrap_or(match s.output {
            compress::Output::Jpg => Format::Jpg,
            compress::Output::Webp => Format::Webp,
            _ => Format::Png,
        });
        let outputs = compress::Output::ALL
            .into_iter()
            .map(|o| {
                let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    t.prefs.compress.output = o;
                    t.compress_changed(cx);
                }));
                (SharedString::from(o.label()), s.output == o, on)
            })
            .collect();
        let dims = compress::MAX_DIMS
            .into_iter()
            .map(|d| {
                let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    t.prefs.compress.max_dim = d;
                    t.compress_changed(cx);
                }));
                (SharedString::from(if d == 0 { "Original".to_string() } else { d.to_string() }), s.max_dim == d, on)
            })
            .collect();
        let custom = s.max_dim != 0 && !compress::MAX_DIMS.contains(&s.max_dim);
        let quality_on = s.uses_quality(target);
        let quality = self.slider(Knob::Quality, "Quality", format!("{}", s.quality), quality_on, cx);
        let switch = |id: &'static str, label: &'static str, on: bool, f: fn(&mut compress::Settings, bool)| {
            Switch::new(id).checked(on).label(label).on_click(cx.listener(move |t, v: &bool, _, cx| {
                f(&mut t.prefs.compress, *v);
                t.compress_changed(cx);
            }))
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(ui::S4))
            .child(ui::field("Output format", None, ui::segmented("c-out", outputs)))
            .child(quality);
        if let Some(note) = compress::lossless_note(target, &s).filter(|_| !quality_on) {
            body = body.child(ui::hint(note));
        }
        body = body
            .child(ui::field(
                "Max dimension",
                custom.then(|| format!("custom: {} px", s.max_dim)),
                div().flex().flex_col().gap(px(ui::S2)).child(ui::segmented("c-dim", dims)).child(Input::new(&self.custom_dim).rounded(px(tk::R_CONTROL))),
            ))
            .child(switch("c-strip", "Remove metadata", s.strip_metadata, |c, v| c.strip_metadata = v))
            .child(switch("c-alpha", "Keep transparency", s.keep_transparency, |c, v| c.keep_transparency = v));
        if target == Format::Png {
            body = body.child(switch("c-colors", "Smaller file (reduce colors)", s.reduce_colors, |c, v| c.reduce_colors = v));
        }
        if target == Format::Webp {
            body = body.child(switch("c-webp-ll", "Lossless WebP", s.webp_lossless, |c, v| c.webp_lossless = v));
        }
        ui::section("Every picture", true, body)
    }

    fn convert_settings(&self, cx: &mut Context<Self>) -> Div {
        use convert::{Matte, Target};
        let s = self.prefs.convert;
        let to = s.target;
        let quality_on = to.uses_quality(&s);
        let quality = self.slider(Knob::ConvertQuality, "Quality", format!("{}", s.quality), quality_on, cx);
        // Every format as a tile, five to a row; ones this Mac can't write are dimmed.
        let tiles: Vec<_> = Target::ALL.into_iter().map(|f| {
            let tile = ui::chip(("cv-to", f as usize), f.label(), to == f).h(px(tk::CONTROL_H)).justify_center().text_size(px(tk::T13));
            match f.unavailable() {
                Some(why) => tile.opacity(0.4).cursor_default().tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(why).build(w, cx)),
                None => tile.on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    if t.prefs.convert.target != f {
                        t.prefs.convert.target = f;
                        t.convert_changed(cx);
                    }
                })),
            }
        }).collect();
        let switch = |id: &'static str, label: &'static str, on: bool, f: fn(&mut convert::Settings, bool)| {
            Switch::new(id).checked(on).label(label).on_click(cx.listener(move |t, v: &bool, _, cx| {
                f(&mut t.prefs.convert, *v);
                t.convert_changed(cx);
            }))
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(ui::S4))
            .child(ui::field("Convert to", None, div().flex().flex_col().gap(px(ui::S2)).child(div().grid().grid_cols(5).gap(px(ui::S2)).children(tiles)).child(ui::hint(to.about()))))
            .child(quality);
        if let Some(note) = to.quality_note(&s) {
            body = body.child(ui::hint(note));
        }
        if to == Target::Webp {
            body = body.child(switch("cv-webp-ll", "Lossless WebP", s.webp_lossless, |c, v| c.webp_lossless = v));
        }
        if !to.keeps_alpha() {
            let mattes = Matte::ALL
                .into_iter()
                .map(|m| {
                    let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| {
                        t.prefs.convert.matte = m;
                        t.convert_changed(cx);
                    }));
                    (SharedString::from(m.label()), s.matte == m, on)
                })
                .collect();
            body = body.child(ui::field("Transparent areas become", Some(format!("{} has no transparency", to.label())), ui::segmented("cv-matte", mattes)));
        }
        body = body.child(switch("cv-strip", "Remove metadata", s.strip_metadata, |c, v| c.strip_metadata = v));
        ui::section("Every picture", true, body)
    }

    fn cutout_settings(&self, cx: &mut Context<Self>) -> Div {
        let p = &self.prefs;
        let models = div().flex().flex_col().gap(px(ui::S3)).child(ui::eyebrow("Model")).children(Engine::ALL.into_iter().map(|e| self.model_card(e, cx))).children(
            self.download_error.clone().map(|e| div().text_size(px(tk::T12)).line_height(px(17.)).text_color(rgb(tk::error())).child(e)),
        );
        // Backdrop.
        let kinds: Vec<(SharedString, bool, ui::OnClick)> = [("Transparent", 0usize), ("Color", 1), ("Background", 2)]
            .into_iter()
            .map(|(label, k)| {
                let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    t.prefs.backdrop = match k {
                        0 => Backdrop::Transparent,
                        1 => Backdrop::Color([255, 255, 255]),
                        _ => Backdrop::Background(crate::backgrounds::Background::default()),
                    };
                    if let Backdrop::Background(bg) = &t.prefs.backdrop {
                        let bg = bg.clone();
                        t.bg_picker.update(cx, |p, cx| p.set_background(bg, cx));
                    }
                    t.prefs_changed(cx);
                }));
                let on_kind = matches!((&p.backdrop, k), (Backdrop::Transparent, 0) | (Backdrop::Color(_), 1) | (Backdrop::Background(_), 2));
                (SharedString::from(label), on_kind, on)
            })
            .collect();
        let mut backdrop = div().flex().flex_col().gap(px(ui::S3)).child(ui::segmented("backdrop", kinds));
        match &p.backdrop {
            Backdrop::Color(c) => {
                let colors: Vec<[u8; 3]> = [[255, 255, 255], [0, 0, 0]].into_iter().chain(tk::content::SOLIDS.iter().copied()).take(10).collect();
                let current = *c;
                backdrop = backdrop.child(div().flex().flex_wrap().gap(px(ui::S2)).children(colors.into_iter().enumerate().map(|(i, col)| {
                    ui::swatch(("bd-color", i), current == col, div().size_full().bg(gpui_kit::rgb(u32::from_be_bytes([0, col[0], col[1], col[2]])))).size(px(36.)).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                        t.prefs.backdrop = Backdrop::Color(col);
                        t.prefs_changed(cx);
                    }))
                })));
            }
            Backdrop::Background(_) => backdrop = backdrop.child(self.bg_picker.clone()),
            Backdrop::Transparent => {}
        }
        backdrop = backdrop.child(ui::hint("Saving keeps what you see: transparent, or on the color or background."));
        // The edge, and the brushes that fix it by hand.
        let tools: Vec<(SharedString, bool, ui::OnClick)> = [("Restore", refine::Brush::Restore), ("Erase", refine::Brush::Erase)]
            .into_iter()
            .map(|(label, b)| {
                // Picking a brush opens the big preview to paint on; again puts it down.
                let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    t.brush = (t.brush != Some(b)).then_some(b);
                    t.enlarge(t.brush.is_some(), cx);
                }));
                (SharedString::from(label), self.brush == Some(b), on)
            })
            .collect();
        let (can_undo, can_redo) = match self.selected().map(|i| &i.cut) {
            Some(Cut::Ready(d)) => (!d.strokes.is_empty(), !d.undone.is_empty()),
            _ => (false, false),
        };
        let edge = div()
            .flex()
            .flex_col()
            .gap(px(ui::S2))
            .child(self.slider(Knob::Feather, "Feather", format!("{} px", p.edge.feather.round()), true, cx))
            .child(self.slider(Knob::Shift, "Shift edge", format!("{:+} px", p.edge.shift.round()), true, cx))
            .child(ui::segmented("brush", tools))
            .when(self.brush.is_some() || can_undo || can_redo, |d| {
                d.child(self.slider(Knob::BrushSize, "Brush size", format!("{} px", p.brush_size.round()), true, cx))
                    .child(self.slider(Knob::Hardness, "Hardness", format!("{}%", (p.brush_hardness * 100.0).round()), true, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(div().flex_1().child(ui::hint("Paint on the picture.")))
                            .child(ui::icon_button("b-undo", icons::undo(), "Undo stroke  ⌘Z").disabled(!can_undo).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.undo_stroke(cx))))
                            .child(ui::icon_button("b-redo", icons::redo(), "Redo stroke  ⇧⌘Z").disabled(!can_redo).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.redo_stroke(cx)))),
                    )
            })
            .child(div().pt(px(ui::S1)).child(Switch::new("spill").checked(p.edge.spill).label("Remove color spill").on_click(cx.listener(|t, v: &bool, _, cx| {
                t.prefs.edge.spill = *v;
                t.prefs_changed(cx);
            }))));
        let formats = CutFormat::ALL
            .into_iter()
            .map(|f| {
                let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    t.prefs.cut_format = f;
                    t.prefs.save();
                    cx.notify();
                }));
                (SharedString::from(f.label()), p.cut_format == f, on)
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(ui::S4))
            .child(models)
            .child(ui::card().p(px(ui::S3)).child(edge))
            .child(ui::section("Behind the subject", false, backdrop))
            .child(ui::section(
                "Save as",
                false,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(ui::S3))
                    .child(ui::segmented("cut-format", formats))
                    .child(Switch::new("save-mask").checked(p.save_mask).label("Also save the mask").on_click(cx.listener(|t, v: &bool, _, cx| {
                        t.prefs.save_mask = *v;
                        t.prefs.save();
                        cx.notify();
                    })))
                    .child(ui::hint(if p.save_mask {
                        "Each cutout gets a black-and-white mask file (_mask.png) next to it, for editing the cut elsewhere."
                    } else {
                        "Only the cutout is saved. Turn on to also get its black-and-white mask (_mask.png)."
                    })),
            ))
    }

    /// One background-removal model: what it costs and gives, and its download.
    fn model_card(&self, e: Engine, cx: &mut Context<Self>) -> Stateful<Div> {
        let current = self.prefs.engine == e;
        let pick = move |t: &mut Self, cx: &mut Context<Self>| {
            if t.prefs.engine != e {
                t.prefs.engine = e;
                t.prefs.save();
                t.redo_cutouts(cx);
            }
        };
        let (name, about) = match e {
            Engine::Standard => ("U²-Netp", "fast, on this Mac"),
            Engine::HighQuality => ("BiRefNet lite", "finer hair and edges"),
            Engine::Apple => ("Apple Vision", "nothing to download"),
        };
        let model = e.model();
        let size = model.map_or("Built into macOS".to_string(), |m| m.size_label());
        let tag = (e == Engine::Standard).then(|| ui::tag("Recommended", Some(tk::accent())));
        let loading = model.and_then(|m| self.download.as_ref().filter(|d| d.model.id == m.id));
        let mut card = ui::info_card(name, tag, format!("{size} · {about}"), current);
        if let Some(d) = loading {
            card = card.child(
                div()
                    .pt(px(ui::S1))
                    .flex()
                    .items_center()
                    .gap(px(ui::S3))
                    .child(div().flex_1().child(ui::step_bar("dl-bar", d.fraction())))
                    .child(div().text_size(px(tk::T12)).font_features(ui::tnum()).child(format!("{:.0}%", d.fraction() * 100.0)))
                    .child(ui::card_button("dl-cancel", cx).label("Cancel").on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if let Some(d) = &t.download {
                            d.cancel();
                        }
                        cx.notify();
                    }))),
            );
        } else if let Some(m) = model {
            if !m.installed() {
                let go = ui::card_button(("dl-go", e as usize), cx)
                    .label(if m.partial() > 0 { "Resume download" } else { "Download" })
                    .tooltip("Once, from GitHub (rembg's ONNX export), checked with SHA-256 and kept on this Mac")
                    .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        pick(t, cx);
                        t.download_model(cx);
                    }));
                let licenses = ui::link(("credits", e as usize), "Licenses").on_click(|_: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    crate::credits::open(cx)
                });
                card = card.child(div().pt(px(ui::S1)).flex().items_center().gap(px(ui::S3)).child(go).child(licenses));
            } else if current {
                card = card.child(div().pt(px(ui::S1)).flex().child(ui::danger_button("dl-delete", cx).h(px(tk::CONTROL_H)).px(px(ui::S3 + 2.0)).text_size(px(tk::T13)).label("Delete model").on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    t.delete_model(m, cx)
                }))));
            }
        }
        ui::focusable(div().id(("model", e as usize)).rounded(px(tk::R_TILE)).cursor_pointer()).active(|s| s).child(card).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| pick(t, cx)))
    }

    fn pdf_settings(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.prefs.pdf;
        macro_rules! seg {
            ($id:literal, $all:expr, $get:expr, $set:expr) => {
                ui::segmented(
                    $id,
                    $all.into_iter()
                        .map(|v| {
                            let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| {
                                $set(&mut t.prefs.pdf, v);
                                t.pdf_done = None;
                                t.prefs_changed(cx);
                            }));
                            (SharedString::from(v.label()), $get(s) == v, on)
                        })
                        .collect(),
                )
            };
        }
        let mut body = div().flex().flex_col().gap(px(ui::S4)).child(ui::field("Page size", None, seg!("pdf-size", pdf::PageSize::ALL, |s: &pdf::Setup| s.size, |p: &mut pdf::Setup, v| p.size = v)));
        if s.size == pdf::PageSize::FitImage {
            let dpis = crate::editor::export::DPI_CHOICES
                .into_iter()
                .map(|d| {
                    let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| {
                        t.prefs.pdf.dpi = d;
                        t.pdf_done = None;
                        t.prefs_changed(cx);
                    }));
                    (SharedString::from(format!("{d} dpi")), s.dpi == d, on)
                })
                .collect();
            body = body.child(ui::field("Resolution", Some("sets the page size".into()), ui::segmented("pdf-dpi", dpis)));
        } else {
            body = body
                .child(ui::field("Orientation", None, seg!("pdf-orient", pdf::Orientation::ALL, |s: &pdf::Setup| s.orientation, |p: &mut pdf::Setup, v| p.orientation = v)))
                .child(ui::field("Fit", None, seg!("pdf-fit", pdf::Fit::ALL, |s: &pdf::Setup| s.fit, |p: &mut pdf::Setup, v| p.fit = v)))
                .child(self.slider(Knob::Margin, "Margin", format!("{} mm", s.margin_mm.round()), true, cx));
        }
        body = body
            .child(self.slider(Knob::PdfQuality, "Quality", format!("{}", s.quality), true, cx))
            .child(ui::hint("At 100, JPEGs go in untouched and screenshots losslessly. Lower re-encodes as JPEG (and downsamples past 300 dpi on paper). Transparent pictures always go in losslessly."))
            .child(Switch::new("pdf-numbers").checked(s.page_numbers).label("Add page numbers").on_click(cx.listener(|t, v: &bool, _, cx| {
                t.prefs.pdf.page_numbers = *v;
                t.pdf_done = None;
                t.prefs_changed(cx);
            })))
            .child(ui::field("Title", None, Input::new(&self.title).rounded(px(tk::R_CONTROL))));
        let status = if let Some(j) = &self.pdf_job {
            let v = j.done.load(Ordering::Relaxed) as f32 / j.total.max(1) as f32;
            Some(
                ui::info_card(format!("Writing {:.0}%", v * 100.0), Some(ui::tag("Working", Some(tk::accent()))), plural(j.total, "page"), false)
                    .child(div().pt(px(ui::S1)).child(ui::step_bar("pdf-bar", v)))
                    .child(div().pt(px(ui::S2)).flex().child(ui::card_button("pdf-cancel", cx).label("Cancel").on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                        if let Some(j) = &t.pdf_job {
                            j.cancel.store(true, Ordering::Relaxed);
                        }
                        cx.notify();
                    })))),
            )
        } else {
            self.pdf_done.as_ref().map(|d| {
                let path = d.path.clone();
                let detail = if d.bytes > pdf::WARN_BYTES { "Over 20 MB. Lower the quality, or pick A4 or Letter, for a smaller file.".to_string() } else { format!("{} · {}", plural(d.pages, "page"), human_size(d.bytes)) };
                ui::info_card("Saved", Some(ui::tag("Done", Some(tk::text_soft()))), detail, false)
                    .child(div().pt(px(ui::S2)).flex().child(ui::paper_button("pdf-show", cx).label("Show in Finder").on_click(move |_, _, cx| cx.reveal_path(&path))))
            })
        };
        div().flex().flex_col().gap(px(ui::S4)).children(status).child(ui::section("Pages", true, body))
    }

    /// What a picture's card says about it: the tag on the picture (with its dot), and the
    /// line under its name.
    fn card_state(&self, it: &Item) -> (SharedString, Option<u32>, String) {
        let (good, quiet, bad) = (Some(tk::accent()), Some(tk::text_soft()), Some(tk::error()));
        let dims = if it.dims.0 > 0 { format!("{} × {}", it.dims.0, it.dims.1) } else { human_size(it.bytes) };
        if let Some(e) = &it.load_error {
            return ("Can't open".into(), bad, e.clone());
        }
        match self.mode {
            Mode::Compress => match &it.compressed {
                Job::Done(_, o) if o.already_optimized => ("Already small".into(), quiet, format!("{} · kept as it is", human_size(o.before))),
                Job::Done(_, o) => (format!("−{:.0}%", o.percent_saved()).into(), good, format!("{} → {}", human_size(o.before), human_size(o.after))),
                Job::Failed(_, e) => ("Failed".into(), bad, e.clone()),
                Job::Running(_) => ("Compressing…".into(), None, human_size(it.bytes)),
                Job::Idle => ("Waiting".into(), None, human_size(it.bytes)),
            },
            Mode::Convert => match &it.converted {
                Job::Done(_, o) if o.already => (format!("Already {}", o.target.label()).into(), quiet, human_size(o.before)),
                Job::Done(_, o) => (format!("{}{}", o.target.label(), resized_note(o)).into(), good, format!("{} → {}", human_size(o.before), human_size(o.after))),
                Job::Failed(_, e) => ("Failed".into(), bad, e.clone()),
                Job::Running(_) => ("Converting…".into(), None, human_size(it.bytes)),
                Job::Idle => ("Waiting".into(), None, human_size(it.bytes)),
            },
            Mode::Cutout => match &it.cut {
                Cut::Ready(d) if d.low_confidence => ("No clear subject".into(), bad, "Try Apple Vision or the larger model".into()),
                Cut::Ready(_) => ("Ready".into(), good, format!("{dims} → {}", self.prefs.cut_format.label())),
                Cut::Failed(e) => ("Failed".into(), bad, e.clone()),
                Cut::Running => ("Finding the subject…".into(), None, dims),
                Cut::Idle => (if self.prefs.engine.ready() { "Waiting" } else { "Needs a model" }.into(), None, dims),
            },
            Mode::Pdf => (SharedString::default(), None, format!("{dims} px · {}", human_size(it.bytes))),
        }
    }

    /// One picture of the batch: its result, how it's going, and on hover what to do with it.
    fn card(&self, it: &Item, w: f32, h: f32, cx: &mut Context<Self>) -> AnyElement {
        let id = it.id;
        let selected = self.sel == Some(id);
        let ready = self.result_ready(it);
        let (state, dot, detail) = self.card_state(it);
        let picture = match (&it.cut, self.mode) {
            (Cut::Ready(d), Mode::Cutout) => Some(d.thumb.clone()),
            _ => it.thumb.clone(),
        };
        let group: SharedString = format!("tool-card-{id}").into();
        let disc = |key: &'static str, icon: gpui_kit::component::Icon, tip: &'static str| ui::disc_button((key, id as usize), icon, tip, cx).size(px(tk::CONTROL_H)).bg(rgb(tk::void()));
        let actions = div()
            .absolute()
            .top(px(ui::S2 + 2.0))
            .right(px(ui::S2 + 2.0))
            .flex()
            .gap(px(ui::S1 + 2.0))
            .opacity(0.0)
            .group_hover(group.clone(), |d| d.opacity(1.0))
            .when(self.mode == Mode::Cutout && ready, |d| {
                d.child(disc("to-editor", icons::edit(), if self.return_to.is_some() { "Add to the editor as a layer" } else { "Open in the editor" }).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    t.send_cutout(id, false, cx);
                })))
                .child(disc("to-bg", icons::background(), "Use as a background").on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    t.send_cutout(id, true, cx);
                })))
            })
            .when(ready, |d| {
                d.child(disc("save", icons::save(), "Save next to the original").on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    t.save_item(id, None, cx);
                })))
                .child(disc("copy", icons::copy(), "Copy").on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    t.copy_item(id, cx);
                })))
            })
            .child(disc("remove", icons::close(), "Take out of the batch").on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                t.remove_item(id, cx);
            })));
        let frame = div()
            .relative()
            .w(px(w))
            .h(px(h))
            .rounded(px(tk::R_TILE))
            .overflow_hidden()
            .bg(rgb(tk::card()))
            .children(picture.map(|t| img(t).absolute().inset_0().size_full().rounded(px(tk::R_TILE)).object_fit(ObjectFit::Cover)))
            .child(div().absolute().inset_0().rounded(px(tk::R_TILE)).bg(tk::scrim(0.4)).opacity(0.0).group_hover(group.clone(), |d| d.opacity(1.0)))
            .child(div().absolute().left(px(ui::S2)).bottom(px(ui::S2)).child(ui::tag(state, dot)))
            .child(actions)
            .when(selected, |d| d.child(div().absolute().inset_0().rounded(px(tk::R_TILE)).border_2().border_color(rgb(tk::accent()))));
        ui::focusable(div().id(("item", id as usize)).group(group).w(px(w)).flex().flex_col().rounded(px(tk::R_TILE)).cursor_pointer())
            // The buttons on it are pressed on their own.
            .active(|s| s)
            .child(frame)
            .child(
                div()
                    .pt(px(ui::S2))
                    .px(px(ui::S1))
                    .child(div().text_size(px(tk::T13)).line_height(px(18.)).font_weight(FontWeight::MEDIUM).truncate().child(it.name.clone()))
                    .child(div().text_size(px(tk::T12)).line_height(px(17.)).font_features(ui::tnum()).text_color(rgb(tk::text_soft())).truncate().child(detail)),
            )
            .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.select(id, cx)))
            .into_any_element()
    }

    /// The pictures in as many columns as fit, each going to the shortest one.
    fn cards(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let n = ((width + CARD_GAP) / (CARD_MIN + CARD_GAP)).floor().max(1.0) as usize;
        let w = ((width - CARD_GAP * (n - 1) as f32) / n as f32).floor();
        let mut columns: Vec<(f32, Vec<AnyElement>)> = (0..n).map(|_| (0.0, Vec::new())).collect();
        for it in &self.items {
            let shape = if it.dims.0 > 0 { it.dims.0 as f32 / it.dims.1 as f32 } else { 4.0 / 3.0 };
            let h = (w / shape.clamp(0.7, 1.9)).round();
            let to = (0..n).min_by(|&a, &b| columns[a].0.total_cmp(&columns[b].0)).unwrap_or(0);
            columns[to].1.push(self.card(it, w, h, cx));
            columns[to].0 += h + 54.0;
        }
        div().flex().items_start().gap(px(CARD_GAP)).children(columns.into_iter().map(|(_, c)| div().w(px(w)).flex_none().flex().flex_col().gap(px(ui::S4)).children(c)))
    }

    /// A page of the PDF: drag it by its grip to move it.
    fn row(&self, n: usize, it: &Item, cx: &mut Context<Self>) -> AnyElement {
        let id = it.id;
        let selected = self.sel == Some(id);
        let (_, _, detail) = self.card_state(it);
        let rows = self.list_rows.clone();
        let dragging = self.drag_page.is_some_and(|d| d.0 == id);
        ui::focusable(
            ui::card()
                .id(("item", id as usize))
                .relative()
                .flex()
                .items_center()
                .gap(px(ui::S3))
                .p(px(ui::S2 + 2.0))
                .cursor_pointer()
                .border_2()
                .border_color(if selected { gpui_kit::Hsla::from(rgb(tk::accent())) } else { tk::ink(0.0) })
                .hover(|d| d.bg(rgb(tk::raised())))
                .when(dragging, |d| d.opacity(0.5)),
        )
        .active(|s| s)
        .child(canvas(move |b, _, _| rows.borrow_mut().push((id, b)), |_, _, _, _| {}).absolute().size_full())
        .child(
            div().id(("grip", id as usize)).flex_none().cursor_grab().child(icons::dots().size(px(tk::ICON_SM)).text_color(rgb(tk::text_soft()))).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    t.drag_page = Some((id, f32::from(ev.position.y)));
                    cx.notify();
                }),
            ),
        )
        .child(div().w(px(22.)).flex_none().text_size(px(tk::T12)).font_weight(FontWeight::SEMIBOLD).font_features(ui::tnum()).text_color(rgb(tk::accent())).child(format!("{n:02}")))
        .child(div().size(px(48.)).flex_none().rounded(px(tk::R_CONTROL)).overflow_hidden().bg(rgb(tk::raised())).children(it.thumb.clone().map(|t| ui::image_fill(t, tk::R_CONTROL))))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(tk::T14)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).truncate().child(it.name.clone()))
                .child(div().text_size(px(tk::T12)).line_height(px(17.)).font_features(ui::tnum()).text_color(rgb(tk::text_soft())).truncate().child(detail)),
        )
        .child(ui::icon_button(("remove", id as usize), icons::close(), "Take out of the PDF").size(px(tk::CONTROL_H)).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            t.remove_item(id, cx);
        })))
        .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.select(id, cx)))
        .into_any_element()
    }

    /// How the batch is going (with Cancel), or what it came to.
    fn progress(&self, cx: &mut Context<Self>) -> Option<Div> {
        let line = div().flex().items_center().gap(px(ui::S3)).text_size(px(tk::T13)).font_features(ui::tnum());
        if let Some(b) = &self.batch {
            let done = b.done.load(Ordering::Relaxed).min(b.total);
            return Some(
                line.child(div().w(px(140.)).child(ui::step_bar("batch-bar", done as f32 / b.total.max(1) as f32)))
                    .child(format!("{done} of {} {}", b.total, if b.label == "Saving" { "saved" } else { "done" }))
                    .child(ui::link("batch-cancel", "Cancel").on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.cancel_batch(cx)))),
            );
        }
        // The sizes before and after, over what's finished.
        let (before, after) = self.items.iter().fold((0u64, 0u64), |(b, a), it| match (self.mode, &it.compressed, &it.converted) {
            (Mode::Compress, Job::Done(_, o), _) => (b + o.before, a + o.after),
            (Mode::Convert, _, Job::Done(_, o)) if !o.already => (b + o.before, a + o.after),
            _ => (b, a),
        });
        (before > 0).then(|| {
            let saved = (1.0 - after as f64 / before as f64) * 100.0;
            line.child(div().text_color(rgb(tk::text_soft())).child(format!("{} → {}", human_size(before), human_size(after))))
                .when(saved >= 1.0, |d| d.child(div().font_weight(FontWeight::SEMIBOLD).child(format!("−{saved:.0}%"))))
        })
    }

    fn batch_section(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        self.list_rows.borrow_mut().clear();
        let width = f32::from(window.viewport_size().width) - crate::nav::width(window) - tk::ASIDE_W - 2.0 * tk::PAGE_X;
        let pdf = self.mode == Mode::Pdf;
        let (over, title) = if pdf { ("Pages", "In this PDF") } else { ("Pictures", "In this batch") };
        let head = div()
            .flex()
            .items_end()
            .justify_between()
            .gap(px(ui::S4))
            .pb(px(ui::S4))
            .child(div().child(ui::eyebrow(over)).child(ui::heading(title)))
            .children(if pdf { (self.items.len() > 1).then(|| div().child(ui::hint("Drag a page by its dots to move it"))) } else { self.progress(cx) });
        let body = if self.items.is_empty() {
            self.drop_zone(cx).into_any_element()
        } else if pdf {
            div().flex().flex_col().gap(px(ui::S2)).children(self.items.iter().enumerate().map(|(i, it)| self.row(i + 1, it, cx))).into_any_element()
        } else {
            self.cards(width, cx).into_any_element()
        };
        div().id("batch").flex_1().min_w_0().h_full().overflow_y_scroll().px(px(tk::PAGE_X)).pt(px(ui::S6)).pb(px(ui::S6)).child(head).child(body)
    }

    /// Where pictures go when there are none yet; a click chooses files.
    fn drop_zone(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        ui::focusable(
            div()
                .id("drop-zone")
                .h(px(200.))
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(ui::S1 + 2.0))
                .rounded(px(tk::R_TILE))
                .border_1()
                .border_dashed()
                .border_color(ui::hairline_strong())
                .cursor_pointer()
                .hover(|d| d.border_color(rgb(tk::PAPER_SOFT))),
        )
        .child(div().text_size(px(tk::T14)).font_weight(FontWeight::MEDIUM).child("Drop pictures here, paste with ⌘V, or click to choose"))
        .child(div().text_size(px(tk::T13)).text_color(rgb(tk::text_soft())).child("PNG, JPG, WebP, HEIC, AVIF, GIF, TIFF or BMP"))
        .on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.choose_files(cx)))
    }
}

/// The batch's columns: at least this wide, this far apart.
const CARD_MIN: f32 = 220.0;
const CARD_GAP: f32 = 16.0;

impl Render for Tools {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.free_stale(window);
        let settings = match self.mode {
            Mode::Compress => self.compress_settings(cx),
            Mode::Convert => self.convert_settings(cx),
            Mode::Cutout => self.cutout_settings(cx),
            Mode::Pdf => self.pdf_settings(cx),
        };
        let aside = ui::aside("tool-settings", ui::heading("Settings"), None::<Div>, settings);
        let toast = self.toast.as_ref().map(|(text, ok, at)| {
            ui::toast_layer(
                // The same for as long as it's the same toast.
                gpui_kit::ElementId::Name(format!("tool-toast-{at:?}").into()),
                ui::toast_pill().child(div().size(px(8.)).rounded_full().bg(rgb(if *ok { tk::success() } else { tk::error() }))).child(text.clone()).child(div().w(px(ui::S2))),
                Some(super::TOAST_FOR),
            )
        });
        let page = div()
            .id("tools")
            .track_focus(&self.focus)
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(tk::void()))
            .text_color(rgb(tk::text()))
            .font_family(tk::font())
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_move(cx.listener(Self::on_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
            .drag_over::<ExternalPaths>(|d, _, _, _| d.bg(ui::accent_tint()))
            .on_drop(cx.listener(|t, paths: &ExternalPaths, _, cx| t.add_paths(paths.paths().to_vec(), cx)))
            .child(self.header(cx))
            .map(|d| {
                if self.big && !self.items.is_empty() {
                    d.child(div().flex_1().min_h_0().flex().child(self.big_stage(window, cx)).child(aside))
                } else {
                    d.child(self.hero(window, cx)).child(ui::split_page(self.batch_section(window, cx), aside))
                }
            })
            .children(toast);
        // In a window of its own it brings the sidebar along.
        let nav = (!self.embedded).then(|| crate::nav::sidebar(Some(crate::nav::Page::Tools), true, window, cx));
        div().size_full().flex().bg(rgb(tk::void())).text_color(rgb(tk::text())).font_family(tk::font()).children(nav).child(page)
    }
}
