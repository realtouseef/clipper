//! Drawing the Image tools window and handling its pointer and keys.

use super::*;
use crate::editor::icons;
use crate::imaging::codec::{Format, human_size};
use crate::ui;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Input;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{
    AnimationExt, AnyElement, ClickEvent, Div, ExternalPaths, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ScrollEvent,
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
            Mode::Compress | Mode::Convert if ev.pressed_button == Some(MouseButton::Left) => {
                let w = f32::from(self.stage.get().size.width).max(1.0);
                self.reveal = (sx / w).clamp(0.0, 1.0);
                cx.notify();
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
        if !matches!(self.mode, Mode::Compress | Mode::Convert) {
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
            "up" | "down" => {
                let k = self.sel.and_then(|id| self.items.iter().position(|i| i.id == id));
                let next = match (k, ks.key.as_str()) {
                    (Some(k), "up") => k.checked_sub(1),
                    (Some(k), _) => (k + 1 < self.items.len()).then_some(k + 1),
                    (None, _) => (!self.items.is_empty()).then_some(0),
                };
                if let Some(n) = next {
                    let id = self.items[n].id;
                    self.select(id, cx);
                }
            }
            "escape" => {
                self.brush = None;
                cx.notify();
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

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = Mode::ALL
            .into_iter()
            .map(|m| {
                let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| t.set_mode(m, cx)));
                (SharedString::from(m.label()), self.mode == m, on)
            })
            .collect();
        let has_items = !self.items.is_empty();
        let primary = match self.mode {
            Mode::Pdf => ui::primary_button("save-pdf")
                .icon(icons::file_text())
                .label("Save PDF")
                .disabled(!has_items || self.pdf_job.is_some())
                .on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.save_pdf(cx))),
            _ => ui::primary_button("save-all").icon(icons::export()).label("Save all").disabled(!has_items).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.save_all(cx))),
        };
        div()
            .h(px(tk::HEADER_H + 8.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(ui::S4))
            .pl(px(tk::TRAFFIC_INSET))
            .pr(px(ui::S6))
            .child(div().flex_none().text_size(px(tk::T18)).font_weight(FontWeight::EXTRA_BOLD).child("Image tools"))
            .child(div().flex_1().flex().justify_center().child(ui::pill_tabs("tool-mode", tabs)))
            .child(ui::secondary_button("add").h(px(tk::BUTTON_H)).px(px(ui::S4)).icon(icons::add_image()).label("Add pictures").tooltip("Add pictures  ⌘O").on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.choose_files(cx))))
            .child(primary)
    }

    fn drop_zone(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(ui::S3))
            .child(div().size(px(64.)).rounded_full().bg(rgb(tk::raised())).flex().items_center().justify_center().child(icons::image().size(px(28.)).text_color(rgb(tk::text_soft()))))
            .child(ui::headline("Drop pictures here", tk::T32).text_center())
            .child(div().text_size(px(tk::T15)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::text_soft())).child("PNG, JPG, WebP, HEIC, AVIF, GIF, TIFF or BMP. Paste with ⌘V, or choose files."))
            .child(div().pt(px(ui::S3)).child(ui::secondary_button("choose").h(px(tk::BUTTON_H)).px(px(ui::S6)).icon(icons::folder()).label("Choose files").on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.choose_files(cx)))))
            .child(ui::hint("Everything happens on this Mac. Originals are never changed."))
    }

    fn compare_stage(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(it) = self.selected() else { return self.drop_zone(cx).into_any_element() };
        // What's shown depends on the mode: the compression or the conversion of this picture.
        let (rev, status, waiting, before_label, after_label): (Option<u64>, Option<String>, &str, String, String) = match self.mode {
            Mode::Convert => {
                let before = format!("Before · {} · {}", source_label(&it.path), human_size(it.bytes));
                match &it.converted {
                    Job::Done(r, o) if o.already => (Some(*r), Some(format!("Already {}: nothing to convert.", o.target.label())), "", before, "Original (kept)".into()),
                    Job::Done(r, o) => (Some(*r), None, "", before, format!("After · {}{} · {}", o.target.label(), resized_note(o), human_size(o.after))),
                    Job::Failed(r, e) => (Some(*r), Some(format!("This picture couldn't be converted: {e}")), "", before, "After".into()),
                    j => (j.rev(), None, "Converting…", before, "After".into()),
                }
            }
            _ => match &it.compressed {
                Job::Done(r, o) if o.already_optimized => (Some(*r), Some("Already optimized: the original is kept as it is.".into()), "", "Before".into(), "Original (kept)".into()),
                Job::Done(r, o) => (Some(*r), None, "", "Before".into(), format!("After · {}", human_size(o.after))),
                Job::Failed(r, _) => (Some(*r), Some("This picture couldn't be compressed.".into()), "", "Before".into(), "After".into()),
                j => (j.rev(), None, "Compressing…", "Before".into(), "After".into()),
            },
        };
        let mode = self.mode;
        let Some(c) = self.compare.as_ref().filter(|c| c.mode == mode && c.id == it.id && Some(c.rev) == rev) else {
            let spin = status.is_none();
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(ui::S3))
                .children(spin.then(|| Spinner::new().color(gpui_kit::Hsla::from(rgb(tk::text_soft())))))
                .child(ui::hint(status.unwrap_or_else(|| waiting.to_string())))
                .into_any_element();
        };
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
        let label = |text: String| div().px(px(ui::S3)).h(px(28.)).flex().items_center().rounded_full().bg(tk::scrim(0.6)).text_size(px(tk::T11)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tk::WHITE)).child(text);
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .child(img(before).absolute().left(px(ox)).top(px(oy)).w(px(dw)).h(px(dh)).object_fit(ObjectFit::Fill))
            .child(div().absolute().left(px(line)).top(px(oy)).w(px((ox + dw - line).max(0.0))).h(px(dh)).overflow_hidden().child(img(after).absolute().left(px(ox - line)).top_0().w(px(dw)).h(px(dh)).object_fit(ObjectFit::Fill)))
            .child(div().absolute().left(px(line - 1.0)).top(px(oy)).w(px(2.)).h(px(dh)).bg(rgb(tk::WHITE)))
            .child(div().absolute().left(px(line - 14.0)).top(px(oy + dh / 2.0 - 14.0)).size(px(28.)).rounded_full().bg(rgb(tk::WHITE)).shadow(ui::float_shadow()))
            .child(div().absolute().top(px(ui::S4)).left(px(ui::S4)).child(label(before_label)))
            .child(div().absolute().top(px(ui::S4)).right(px(ui::S4)).child(label(after_label)))
            .child(div().absolute().bottom(px(ui::S4)).left_0().right_0().flex().justify_center().child(div().px(px(ui::S3)).h(px(28.)).flex().items_center().rounded_full().bg(tk::scrim(0.6)).text_size(px(tk::T11)).text_color(rgb(tk::WHITE)).child(status.unwrap_or_else(|| "100% · drag to compare · scroll to look around".into()))))
            .into_any_element()
    }

    fn cutout_stage(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(it) = self.selected() else { return self.drop_zone(cx).into_any_element() };
        if !self.prefs.engine.ready() {
            return div().size_full().flex().flex_col().items_center().justify_center().gap(px(ui::S3)).child(ui::headline("Download a model to start", tk::T24)).child(ui::hint("Background removal runs on this Mac. Pick a model on the right and download it once, or use Apple Vision.")).into_any_element();
        }
        let center = |msg: String, spin: bool| div().size_full().flex().flex_col().items_center().justify_center().gap(px(ui::S3)).children(spin.then(|| Spinner::new().color(gpui_kit::Hsla::from(rgb(tk::text_soft()))))).child(ui::hint(msg)).into_any_element();
        match &it.cut {
            Cut::Failed(e) => return center(format!("Couldn't remove the background: {e}"), false),
            Cut::Idle | Cut::Running => return center("Finding the subject…".into(), true),
            Cut::Ready(_) => {}
        }
        let Some((_, image, _)) = self.preview.as_ref().filter(|p| p.0 == it.id) else { return center("Preparing the preview…".into(), true) };
        let Some(((x, y, w, h), (iw, _))) = self.cut_rect() else { return center(String::new(), true) };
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
        let Some(it) = self.selected() else { return self.drop_zone(cx).into_any_element() };
        let Some(thumb) = it.proxy.as_ref() else { return div().size_full().flex().items_center().justify_center().child(Spinner::new().color(gpui_kit::Hsla::from(rgb(tk::text_soft())))).into_any_element() };
        let b = self.stage.get();
        let at = pdf::place(&self.prefs.pdf, it.dims.0.max(1), it.dims.1.max(1));
        let (px0, py0, pw, ph) = fit_in(at.page.0, at.page.1, f32::from(b.size.width), f32::from(b.size.height) - 40.0, ui::S6);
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
            .child(div().absolute().bottom(px(ui::S2)).left_0().right_0().flex().justify_center().child(ui::hint(format!("Page {page_no} of {} · {:.0} × {:.0} pt", self.items.len(), at.page.0, at.page.1))))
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
            Switch::new(id).cursor_pointer().large().checked(on).label(label).on_click(cx.listener(move |t, v: &bool, _, cx| {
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
                div().flex().flex_col().gap(px(ui::S2)).child(ui::segmented("c-dim", dims)).child(Input::new(&self.custom_dim).large()),
            ))
            .child(switch("c-strip", "Remove metadata", s.strip_metadata, |c, v| c.strip_metadata = v))
            .child(switch("c-alpha", "Keep transparency", s.keep_transparency, |c, v| c.keep_transparency = v));
        if target == Format::Png {
            body = body.child(switch("c-colors", "Smaller file (reduce colors)", s.reduce_colors, |c, v| c.reduce_colors = v));
        }
        if target == Format::Webp {
            body = body.child(switch("c-webp-ll", "Lossless WebP", s.webp_lossless, |c, v| c.webp_lossless = v));
        }
        // Totals over the finished results.
        let (before, after, n) = self.items.iter().fold((0u64, 0u64, 0usize), |(b, a, n), it| match &it.compressed {
            Job::Done(_, o) => (b + o.before, a + o.after, n + 1),
            _ => (b, a, n),
        });
        if n > 0 {
            let pct = if before > 0 { (1.0 - after as f64 / before as f64) * 100.0 } else { 0.0 };
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(tk::T13)).text_color(rgb(tk::text_soft())).child(format!("{} done", plural(n, "picture"))))
                    .child(div().text_size(px(tk::T13)).font_weight(FontWeight::SEMIBOLD).font_features(ui::tnum()).child(format!("{} → {}  −{pct:.0}%", human_size(before), human_size(after)))),
            );
        }
        ui::section("Compress", true, body)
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
            Switch::new(id).cursor_pointer().large().checked(on).label(label).on_click(cx.listener(move |t, v: &bool, _, cx| {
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
        // Totals over the converted pictures.
        let (before, after, n) = self.items.iter().fold((0u64, 0u64, 0usize), |(b, a, n), it| match &it.converted {
            Job::Done(_, o) if !o.already => (b + o.before, a + o.after, n + 1),
            _ => (b, a, n),
        });
        if n > 0 {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(tk::T13)).text_color(rgb(tk::text_soft())).child(format!("{} converted", plural(n, "picture"))))
                    .child(div().text_size(px(tk::T13)).font_weight(FontWeight::SEMIBOLD).font_features(ui::tnum()).child(format!("{} → {}", human_size(before), human_size(after)))),
            );
        }
        ui::section("Convert", true, body)
    }

    fn cutout_settings(&self, cx: &mut Context<Self>) -> Div {
        let p = &self.prefs;
        let engines = Engine::ALL
            .into_iter()
            .map(|e| {
                let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    if t.prefs.engine != e {
                        t.prefs.engine = e;
                        t.prefs.save();
                        t.redo_cutouts(cx);
                    }
                }));
                (SharedString::from(e.label()), p.engine == e, on)
            })
            .collect();
        let mut model = div().flex().flex_col().gap(px(ui::S3)).child(ui::segmented("engine", engines)).child(ui::hint(p.engine.detail()));
        if let Some(m) = p.engine.model() {
            if let Some(d) = self.download.as_ref().filter(|d| d.model.id == m.id) {
                model = model.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(ui::S3))
                        .child(div().flex_1().child(Progress::new("dl").value(d.fraction() * 100.0).color(rgb(tk::selected()))))
                        .child(div().text_size(px(tk::T11)).font_features(ui::tnum()).child(format!("{:.0}%", d.fraction() * 100.0)))
                        .child(ui::ghost_button("dl-cancel").label("Cancel").on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                            if let Some(d) = &t.download {
                                d.cancel();
                            }
                            cx.notify();
                        }))),
                );
            } else if m.installed() {
                model = model.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().flex().items_center().gap(px(ui::S2)).child(icons::circle_check().size(px(tk::ICON_SM)).text_color(rgb(tk::success()))).child(div().text_size(px(tk::T13)).child(format!("Installed · {}", m.size_label()))))
                        .child(ui::danger_button("dl-delete", cx).label("Delete").on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.delete_model(m, cx)))),
                );
            } else {
                let partial = m.partial();
                model = model.child(
                    ui::secondary_button("dl-go")
                        .h(px(tk::BUTTON_H))
                        .w_full()
                        .icon(icons::export())
                        .label(if partial > 0 { format!("Resume download ({})", m.size_label()) } else { format!("Download ({})", m.size_label()) })
                        .on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.download_model(cx))),
                );
                model = model.child(ui::hint("Downloaded once from GitHub (rembg's ONNX export), checked with SHA-256, kept on this Mac. The only network use in Clippy."));
                model = model.child(ui::ghost_button("credits").label("Models and licenses").on_click(|_: &ClickEvent, _, cx| crate::credits::open(cx)));
            }
            if let Some(e) = &self.download_error {
                model = model.child(div().text_size(px(tk::T11)).text_color(rgb(tk::error())).child(e.clone()));
            }
        }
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
        // Edge.
        let edge = div()
            .flex()
            .flex_col()
            .gap(px(ui::S3))
            .child(self.slider(Knob::Feather, "Feather", format!("{} px", p.edge.feather.round()), true, cx))
            .child(self.slider(Knob::Shift, "Shift edge", format!("{:+} px", p.edge.shift.round()), true, cx))
            .child(Switch::new("spill").cursor_pointer().large().checked(p.edge.spill).label("Remove color spill").on_click(cx.listener(|t, v: &bool, _, cx| {
                t.prefs.edge.spill = *v;
                t.prefs_changed(cx);
            })));
        // Brushes.
        let tools: Vec<(SharedString, bool, ui::OnClick)> = [("Off", None), ("Restore", Some(refine::Brush::Restore)), ("Erase", Some(refine::Brush::Erase))]
            .into_iter()
            .map(|(label, b)| {
                let on: ui::OnClick = Box::new(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    t.brush = b;
                    cx.notify();
                }));
                (SharedString::from(label), self.brush == b, on)
            })
            .collect();
        let (can_undo, can_redo) = match self.selected().map(|i| &i.cut) {
            Some(Cut::Ready(d)) => (!d.strokes.is_empty(), !d.undone.is_empty()),
            _ => (false, false),
        };
        let brushes = div()
            .flex()
            .flex_col()
            .gap(px(ui::S3))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(ui::S2))
                    .child(div().flex_1().child(ui::segmented("brush", tools)))
                    .child(ui::icon_button("b-undo", icons::undo(), "Undo stroke  ⌘Z").disabled(!can_undo).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.undo_stroke(cx))))
                    .child(ui::icon_button("b-redo", icons::redo(), "Redo stroke  ⇧⌘Z").disabled(!can_redo).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.redo_stroke(cx)))),
            )
            .child(self.slider(Knob::BrushSize, "Size", format!("{} px", p.brush_size.round()), true, cx))
            .child(self.slider(Knob::Hardness, "Hardness", format!("{}%", (p.brush_hardness * 100.0).round()), true, cx))
            .child(ui::hint("Paint on the picture: Restore brings parts back, Erase removes them. The original is never changed."));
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
            .child(ui::section("Model", true, model))
            .child(ui::section("Background", false, backdrop))
            .child(ui::section("Edge", false, edge))
            .child(ui::section("Clean up", false, brushes))
            .child(ui::section(
                "Save as",
                false,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(ui::S3))
                    .child(ui::segmented("cut-format", formats))
                    .child(Switch::new("save-mask").cursor_pointer().large().checked(p.save_mask).label("Also save the mask").on_click(cx.listener(|t, v: &bool, _, cx| {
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
            .child(Switch::new("pdf-numbers").cursor_pointer().large().checked(s.page_numbers).label("Add page numbers").on_click(cx.listener(|t, v: &bool, _, cx| {
                t.prefs.pdf.page_numbers = *v;
                t.pdf_done = None;
                t.prefs_changed(cx);
            })))
            .child(ui::field("Title", None, Input::new(&self.title).large()));
        if let Some(j) = &self.pdf_job {
            let v = j.done.load(Ordering::Relaxed) as f32 / j.total.max(1) as f32;
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(ui::S3))
                    .child(div().flex_1().child(Progress::new("pdf-progress").value(v * 100.0).color(rgb(tk::selected()))))
                    .child(ui::ghost_button("pdf-cancel").label("Cancel").on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                        if let Some(j) = &t.pdf_job {
                            j.cancel.store(true, Ordering::Relaxed);
                        }
                        cx.notify();
                    }))),
            );
        }
        if let Some(d) = &self.pdf_done {
            let path = d.path.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(tk::T13)).font_weight(FontWeight::SEMIBOLD).child(format!("{} · {}", plural(d.pages, "page"), human_size(d.bytes))))
                    .child(ui::ghost_button("pdf-show").label("Show in Finder").on_click(move |_, _, cx| cx.reveal_path(&path))),
            );
            if d.bytes > pdf::WARN_BYTES {
                body = body.child(div().text_size(px(tk::T11)).line_height(px(18.)).text_color(rgb(tk::warning())).child("Over 20 MB. Lower the quality, or pick A4 or Letter (sharper pictures are downsampled to 300 dpi) for a smaller file."));
            }
        }
        ui::section("PDF", true, body)
    }

    fn row(&self, it: &Item, cx: &mut Context<Self>) -> AnyElement {
        let id = it.id;
        let selected = self.sel == Some(id);
        let (status, ok): (String, Option<bool>) = if let Some(e) = &it.load_error {
            (e.clone(), Some(false))
        } else {
            match self.mode {
                Mode::Compress => match &it.compressed {
                    Job::Done(_, o) if o.already_optimized => (format!("Already optimized · {}", human_size(o.before)), Some(true)),
                    Job::Done(_, o) => (format!("−{:.0}% · {} → {}", o.percent_saved(), human_size(o.before), human_size(o.after)), Some(true)),
                    Job::Failed(_, e) => (format!("Failed: {e}"), Some(false)),
                    Job::Running(_) => (format!("{} · compressing…", human_size(it.bytes)), None),
                    Job::Idle => (human_size(it.bytes), None),
                },
                Mode::Cutout => match &it.cut {
                    Cut::Ready(d) if d.low_confidence => ("No clear subject".into(), Some(false)),
                    Cut::Ready(d) => (format!("Ready · {}", d.engine.label()), Some(true)),
                    Cut::Failed(e) => (format!("Failed: {e}"), Some(false)),
                    Cut::Running => ("Removing the background…".into(), None),
                    Cut::Idle => (if self.prefs.engine.ready() { "Waiting".into() } else { "Needs a model".into() }, None),
                },
                Mode::Convert => match &it.converted {
                    Job::Done(_, o) if o.already => (format!("Already {} · {}", o.target.label(), human_size(o.before)), Some(true)),
                    // The name already says what it was.
                    Job::Done(_, o) => (format!("{}{} · {} → {}", o.target.label(), resized_note(o), human_size(o.before), human_size(o.after)), Some(true)),
                    Job::Failed(_, e) => (format!("Failed: {e}"), Some(false)),
                    Job::Running(_) => (format!("{} · converting…", human_size(it.bytes)), None),
                    Job::Idle => (human_size(it.bytes), None),
                },
                Mode::Pdf => (format!("{} × {} px · {}", it.dims.0, it.dims.1, human_size(it.bytes)), None),
            }
        };
        let ready = match self.mode {
            Mode::Compress => matches!(it.compressed, Job::Done(..)),
            Mode::Convert => matches!(&it.converted, Job::Done(_, o) if !o.already),
            Mode::Cutout => matches!(it.cut, Cut::Ready(_)),
            Mode::Pdf => false,
        };
        let rows = self.list_rows.clone();
        let small = |b: gpui_kit::component::button::Button| b.size(px(32.)).ghost();
        let actions = div()
            .flex()
            .flex_none()
            .gap(px(2.))
            .when(matches!(self.mode, Mode::Compress | Mode::Convert), |d| {
                d.child(small(ui::icon_button(("cmp", id as usize), icons::eye(), "Compare")).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    t.select(id, cx);
                })))
            })
            .when(self.mode == Mode::Cutout && ready, |d| {
                d.child(small(ui::icon_button(("to-editor", id as usize), icons::edit(), if self.return_to.is_some() { "Add to the editor as a layer" } else { "Open in the editor" })).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    t.send_cutout(id, false, cx);
                })))
                .child(small(ui::icon_button(("to-bg", id as usize), icons::background(), "Use as a background")).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    t.send_cutout(id, true, cx);
                })))
            })
            .when(self.mode != Mode::Pdf, |d| {
                d.child(small(ui::icon_button(("save", id as usize), icons::save(), "Save next to the original")).disabled(!ready).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    t.save_item(id, None, cx);
                })))
                .child(small(ui::icon_button(("copy", id as usize), icons::copy(), "Copy")).disabled(!ready).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    t.copy_item(id, cx);
                })))
            })
            .child(small(ui::icon_button(("remove", id as usize), icons::close(), "Remove from the list")).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                t.remove_item(id, cx);
            })));
        let dragging = self.drag_page.is_some_and(|d| d.0 == id);
        ui::focusable(
            div()
                .id(("item", id as usize))
                .relative()
                .flex()
                .items_center()
                .gap(px(ui::S3))
                .p(px(ui::S2))
                .rounded(px(tk::R_CONTROL + 4.0))
                .cursor_pointer()
                .border_2()
                .border_color(if selected { gpui_kit::Hsla::from(rgb(tk::selected())) } else { tk::ink(0.0) })
                .hover(|d| d.bg(rgb(tk::raised())))
                .when(dragging, |d| d.opacity(0.5)),
        )
        .child(canvas(move |b, _, _| rows.borrow_mut().push((id, b)), |_, _, _, _| {}).absolute().size_full())
        .when(self.mode == Mode::Pdf, |d| {
            d.child(
                div()
                    .id(("grip", id as usize))
                    .flex_none()
                    .cursor_grab()
                    .child(icons::grip().size(px(tk::ICON_SM)).text_color(rgb(tk::text_faint())))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |t, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            t.drag_page = Some((id, f32::from(ev.position.y)));
                            cx.notify();
                        }),
                    ),
            )
        })
        .child(
            div()
                .size(px(48.))
                .flex_none()
                .rounded(px(tk::R_CONTROL))
                .overflow_hidden()
                .bg(rgb(tk::raised()))
                .children(it.thumb.clone().map(|t| ui::image_fill(t, tk::R_CONTROL))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_size(px(tk::T13)).font_weight(FontWeight::SEMIBOLD).truncate().child(it.name.clone()))
                .child(
                    div()
                        .text_size(px(tk::T11))
                        .font_features(ui::tnum())
                        .truncate()
                        .text_color(match ok {
                            Some(false) => rgb(tk::warning()),
                            _ => rgb(tk::text_soft()),
                        })
                        .child(status),
                ),
        )
        .child(actions)
        .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.select(id, cx)))
        .into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> Div {
        self.list_rows.borrow_mut().clear();
        let title = match self.mode {
            Mode::Pdf => format!("Pages ({})", self.items.len()),
            _ => format!("Pictures ({})", self.items.len()),
        };
        let mut body = div().flex().flex_col().gap(px(2.));
        if self.items.is_empty() {
            body = body.child(ui::hint("Nothing here yet. Drop pictures anywhere in this window."));
        }
        for it in &self.items {
            body = body.child(self.row(it, cx));
        }
        if self.mode == Mode::Pdf && self.items.len() > 1 {
            body = body.child(div().pt(px(ui::S2)).child(ui::hint("Drag the handles to reorder the pages.")));
        }
        if let Some(b) = &self.batch {
            let done = b.done.load(Ordering::Relaxed);
            body = body.child(
                div()
                    .pt(px(ui::S3))
                    .flex()
                    .items_center()
                    .gap(px(ui::S3))
                    .child(div().flex_1().flex().flex_col().gap(px(ui::S1)).child(div().text_size(px(tk::T11)).text_color(rgb(tk::text_soft())).child(format!("{} {} of {}", b.label, (done + 1).min(b.total), b.total))).child(Progress::new("batch").value(done as f32 / b.total.max(1) as f32 * 100.0).color(rgb(tk::selected()))))
                    .child(ui::ghost_button("batch-cancel").label("Cancel").on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.cancel_batch(cx)))),
            );
        }
        ui::section(title, false, body)
    }
}

impl Render for Tools {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for img in self.stale.drain(..) {
            let _ = window.drop_image(img);
        }
        let store = self.stage.clone();
        let stage_body = if self.items.is_empty() {
            self.drop_zone(cx).into_any_element()
        } else {
            match self.mode {
                Mode::Compress | Mode::Convert => self.compare_stage(window, cx),
                Mode::Cutout => self.cutout_stage(window, cx),
                Mode::Pdf => self.pdf_stage(cx),
            }
        };
        let cursor = if self.mode == Mode::Cutout && self.brush.is_some() {
            gpui_kit::CursorStyle::Crosshair
        } else if matches!(self.mode, Mode::Compress | Mode::Convert) && self.compare.as_ref().is_some_and(|c| c.mode == self.mode) {
            gpui_kit::CursorStyle::ResizeLeftRight
        } else {
            gpui_kit::CursorStyle::Arrow
        };
        let stage = div()
            .id("stage")
            .flex_1()
            .min_w_0()
            .relative()
            .rounded(px(tk::R_STAGE))
            .bg(rgb(tk::surface()))
            .border_1()
            .border_color(ui::hairline())
            .overflow_hidden()
            .cursor(cursor)
            .child(canvas(move |b, _, _| store.set(b), |_, _, _, _| {}).absolute().size_full())
            .child(stage_body)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_stage_down))
            .on_scroll(cx.listener(Self::on_scroll));
        let settings = match self.mode {
            Mode::Compress => self.compress_settings(cx),
            Mode::Convert => self.convert_settings(cx),
            Mode::Cutout => self.cutout_settings(cx),
            Mode::Pdf => self.pdf_settings(cx),
        };
        let side = div().id("side").w(px(tk::PANEL_W + 40.0)).flex_none().h_full().overflow_y_scrollbar().child(div().flex().flex_col().gap(px(ui::S4)).pb(px(ui::S6)).child(settings).child(self.list(cx)));
        let toast = self.toast.as_ref().map(|(text, ok, at)| {
            ui::toast_layer(
                ("tool-toast", at.elapsed().as_nanos() as usize & 0xffff),
                ui::toast_pill().child(div().size(px(8.)).rounded_full().bg(rgb(if *ok { tk::success() } else { tk::warning() }))).child(text.clone()).child(div().w(px(ui::S2))),
            )
        });
        div()
            .id("tools")
            .track_focus(&self.focus)
            .size_full()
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
            .child(div().flex_1().min_h_0().flex().gap(px(ui::S4)).px(px(ui::S6)).pb(px(ui::S6)).child(stage).child(side))
            .children(toast)
            .with_animation("tools-in", ui::enter(), |el, t| el.opacity(t))
    }
}
