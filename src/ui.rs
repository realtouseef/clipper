//! Shared components for every window: buttons, pill tabs, segmented control, chips, input
//! field, tooltip, popover, toast, dialog and swatch. Every value comes from `theme` tokens;
//! views compose these instead of styling raw divs.
//!
//! Rules carried here so views can't drift: one white primary pill per screen
//! (`primary_button`), outlined secondary pills, ghost buttons; selected = violet fill with
//! white text (or violet wash with a violet edge for cards); floating cards are flat (color
//! and a 1 px line), only popovers and the tool pill get the soft shadow; rec red only on
//! the recording dot and Stop.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::AnimationExt;
use gpui_kit::{App, ClickEvent, Div, ElementId, FontWeight, Hsla, ObjectFit, SharedString, Stateful, Window, div, px, rgb};

use crate::theme as tk;

pub use crate::theme::{R_CONTROL, R_PANEL, S1, S2, S3, S4, S6};

/// Floating panels and dialogs.
pub const R_LG: f32 = tk::R_PANEL;

/// Dividers and borders (stone).
pub fn hairline() -> Hsla {
    rgb(tk::line()).into()
}

/// A stronger edge (focused field, active control).
pub fn hairline_strong() -> Hsla {
    tk::ink(0.35)
}

/// Selected background for list rows and tools: the violet fill.
pub fn accent_tint() -> Hsla {
    rgb(tk::selected()).into()
}


/// The one floating elevation.
pub fn float_shadow() -> Vec<gpui_kit::BoxShadow> {
    tk::float_shadow()
}

/// The tight shadow for overlay windows (see `tk::contact_shadow`).
pub fn contact_shadow() -> Vec<gpui_kit::BoxShadow> {
    tk::contact_shadow()
}

/// Keyboard focus ring: 2 px white with a 2 px gap.
pub fn focus_ring() -> Vec<gpui_kit::BoxShadow> {
    vec![
        gpui_kit::BoxShadow { color: rgb(tk::void()).into(), offset: gpui_kit::point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.), inset: false },
        gpui_kit::BoxShadow { color: rgb(tk::text()).into(), offset: gpui_kit::point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(4.), inset: false },
    ]
}

/// Makes a custom control reachable by Tab and activatable by Return/Space, with the focus ring.
pub fn focusable(el: Stateful<Div>) -> Stateful<Div> {
    el.tab_index(0).focus_visible(|s| s.shadow(focus_ring()))
}

/// A text field has the keyboard, so plain keys are typing and must not fire shortcuts.
/// Key handlers on a window's root see every unbound key the field doesn't stop (letters,
/// space), so they ask this first.
pub fn typing(window: &Window) -> bool {
    window.context_stack().iter().any(|c| c.contains("Input"))
}

/// Fast out, long settle.
pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(4)
}

/// Panel/popover entrance, shortened to nothing under Reduce motion.
pub fn enter() -> gpui_kit::Animation {
    gpui_kit::Animation::new(tk::motion(tk::PANEL_MS)).with_easing(ease_out)
}

// ---------- text ----------

/// A section title: 18, bold, sentence case.
pub fn heading(text: impl Into<SharedString>) -> Div {
    div().text_size(px(tk::T18)).font_weight(FontWeight::BOLD).text_color(rgb(tk::text())).child(text.into())
}

/// The screen headline: 44, extra bold, tight leading.
pub fn headline(text: impl Into<SharedString>, size: f32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px((size * tk::HEADLINE_LEADING).round()))
        .font_weight(FontWeight::EXTRA_BOLD)
        .text_color(rgb(tk::text()))
        .child(text.into())
}

/// Small label above a control.
pub fn eyebrow(text: impl Into<SharedString>) -> Div {
    div().text_size(px(tk::T11)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::text_soft())).child(text.into())
}

/// Explanatory text under controls (kept to about 60 characters a line).
pub fn hint(text: impl Into<SharedString>) -> Div {
    div().max_w(px(60.0 * 6.2)).text_size(px(tk::T11)).line_height(px(18.)).text_color(rgb(tk::text_soft())).child(text.into())
}

/// A labelled field: label (optionally with a value on the right) over its control.
pub fn field(label: impl Into<SharedString>, value: Option<String>, control: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(S2))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(eyebrow(label))
                .children(value.map(|v| div().text_size(px(tk::T11)).text_color(rgb(tk::text())).child(v))),
        )
        .child(control)
}

/// A settings section as a floating card: its title, then its body. Panels are stacks of
/// these (never boxes inside boxes).
pub fn section(title: impl Into<SharedString>, _first: bool, body: impl IntoElement) -> Div {
    card().p(px(S4)).flex().flex_col().gap(px(S3)).child(heading(title)).child(body)
}

/// A thin vertical divider between groups in a bar.
pub fn vdivider(h: f32) -> Div {
    div().w(px(1.)).h(px(h)).flex_none().bg(hairline())
}

/// The `tnum` OpenType feature: digits of equal width, so timecodes don't jitter.
pub fn tnum() -> gpui_kit::FontFeatures {
    gpui_kit::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

/// Tabular numerals for timecodes.
pub fn timecode(text: impl Into<SharedString>) -> Div {
    div().font_features(tnum()).child(text.into())
}

// ---------- buttons ----------

pub type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Kit buttons draw their icon at a size derived from the button's own size (`Size::Size(v)`
/// gives a `0.75 v` icon and 16 px label). Every button here goes through this so icons are
/// `tk::ICON` (22 px, 2.5 px stroke); the height and padding come from the caller's style.
pub fn sized(b: Button) -> Button {
    b.with_size(px(tk::ICON / 0.75))
}

/// The primary action: a white pill with black text, 44 px. At most one per screen (Record,
/// Export, a dialog's confirm).
pub fn primary_button(id: impl Into<ElementId>) -> Button {
    sized(Button::new(id))
        .cursor_pointer()
        .primary()
        .rounded_full()
        .h(px(tk::BUTTON_H))
        .px(px(S6))
        .gap(px(S2))
        .font_weight(FontWeight::SEMIBOLD)
}

/// A violet pill: a highlighted action that isn't the screen's primary ("Suggest zooms").
pub fn violet_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let v = gpui_kit::component::button::ButtonCustomVariant::new(cx)
        .color(rgb(tk::violet()).into())
        .foreground(rgb(tk::WHITE).into())
        .hover(tk::alpha(tk::violet(), 0.88))
        .active(tk::alpha(tk::violet(), 0.8));
    sized(Button::new(id)).cursor_pointer().custom(v).rounded_full().h(px(tk::CONTROL_H + 8.0)).px(px(S4)).gap(px(S2)).font_weight(FontWeight::SEMIBOLD)
}

/// A secondary pill: transparent with a 1 px line edge and white text.
pub fn secondary_button(id: impl Into<ElementId>) -> Button {
    sized(Button::new(id))
        .cursor_pointer()
        .secondary()
        .rounded_full()
        .h(px(tk::CONTROL_H + 8.0))
        .px(px(S4))
        .gap(px(S2))
        .border_1()
        .border_color(hairline())
        .font_weight(FontWeight::SEMIBOLD)
}

/// No edge or fill: soft text, the raised fill on hover.
pub fn ghost_button(id: impl Into<ElementId>) -> Button {
    sized(Button::new(id))
        .cursor_pointer()
        .ghost()
        .rounded_full()
        .h(px(tk::CONTROL_H + 8.0))
        .px(px(S3))
        .gap(px(S2))
        .text_color(rgb(tk::text_soft()))
        .font_weight(FontWeight::SEMIBOLD)
}

/// A destructive action (Delete, Remove, Discard): red text and icon on a faint red wash
/// that deepens on hover.
pub fn danger_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let v = gpui_kit::component::button::ButtonCustomVariant::new(cx)
        .color(tk::alpha(tk::error(), 0.14))
        .foreground(rgb(tk::error()).into())
        .hover(tk::alpha(tk::error(), 0.24))
        .active(tk::alpha(tk::error(), 0.32));
    sized(Button::new(id)).cursor_pointer().custom(v).rounded_full().h(px(tk::CONTROL_H + 8.0)).px(px(S4)).gap(px(S2)).font_weight(FontWeight::SEMIBOLD)
}

/// A destructive confirm in a dialog: a solid red pill with white text.
pub fn danger_solid_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let v = gpui_kit::component::button::ButtonCustomVariant::new(cx)
        .color(rgb(tk::error()).into())
        .foreground(rgb(tk::WHITE).into())
        .hover(tk::alpha(tk::error(), 0.88))
        .active(tk::alpha(tk::error(), 0.8));
    sized(Button::new(id)).cursor_pointer().custom(v).rounded_full().h(px(tk::BUTTON_H)).px(px(S6)).gap(px(S2)).font_weight(FontWeight::SEMIBOLD)
}

/// Icon-only button size.
pub const ICON_BTN: f32 = 40.0;

/// A round icon-only button with a tooltip (label and shortcut).
pub fn icon_button(id: impl Into<ElementId>, icon: Icon, tip: impl Into<SharedString>) -> Button {
    sized(Button::new(id)).cursor_pointer().ghost().rounded_full().size(px(ICON_BTN)).icon(icon).tooltip(tip)
}

/// A round red icon-only button for deleting (trash), with a tooltip.
pub fn danger_icon_button(id: impl Into<ElementId>, icon: Icon, tip: impl Into<SharedString>, cx: &App) -> Button {
    let v = gpui_kit::component::button::ButtonCustomVariant::new(cx)
        .color(tk::alpha(tk::error(), 0.14))
        .foreground(rgb(tk::error()).into())
        .hover(tk::alpha(tk::error(), 0.24))
        .active(tk::alpha(tk::error(), 0.32));
    sized(Button::new(id)).cursor_pointer().custom(v).rounded_full().size(px(ICON_BTN)).icon(icon).tooltip(tip)
}

/// What a round button over a picture means, said by its fill.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OnImage {
    /// White with a black icon: open it to edit.
    Primary,
    /// Violet with a white icon: the highlighted action (Copy).
    Accent,
    /// Green with a white icon: just done (Copied).
    Done,
    /// Red with a white icon: delete.
    Danger,
}

/// Size of a round button over a picture: a comfortable target on a small thumbnail.
pub const ON_IMAGE_BTN: f32 = tk::BUTTON_H;

/// A solid round icon button floating over the user's pixels (the screenshot cards). The
/// fill reads on any picture; a tight shadow edges it against a picture of the same color. `busy` shows
/// a spinner in place of the icon and ignores clicks.
pub fn image_button(
    id: impl Into<ElementId>,
    icon: Icon,
    tip: impl Into<SharedString>,
    tone: OnImage,
    busy: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let (fill, fg) = match tone {
        OnImage::Primary => (tk::WHITE, tk::BLACK),
        OnImage::Accent => (tk::violet(), tk::WHITE),
        OnImage::Done => (tk::success(), tk::WHITE),
        OnImage::Danger => (tk::error(), tk::WHITE),
    };
    // Solid in every state (a translucent fill would let the picture through). The kit's
    // custom variant rests at a 20 % wash, so the resting fill is set on the button itself;
    // hover and press shade it.
    let base: Hsla = rgb(fill).into();
    let shade = |d: f32| Hsla { l: (base.l + d).clamp(0.0, 1.0), ..base };
    let (hover, active) = if tone == OnImage::Primary { (shade(-0.08), shade(-0.14)) } else { (shade(0.06), shade(-0.05)) };
    let v = gpui_kit::component::button::ButtonCustomVariant::new(cx).color(base).foreground(rgb(fg).into()).hover(hover).active(active);
    let button = sized(Button::new(id))
        .cursor_pointer()
        .custom(v)
        .bg(base)
        .rounded_full()
        .size(px(ON_IMAGE_BTN))
        .icon(icon)
        .tooltip(tip)
        .loading(busy)
        .on_click(move |e, window, cx| {
            cx.stop_propagation();
            if !busy {
                on_click(e, window, cx);
            }
        });
    div().flex_none().rounded_full().shadow(contact_shadow()).child(button)
}

// ---------- tabs, segmented, chips ----------

/// One pill in a tab row or filter row: violet fill when selected, raised on hover.
pub fn pill(id: impl Into<ElementId>, label: impl Into<SharedString>, selected: bool) -> Stateful<Div> {
    focusable(
        div()
            .id(id)
            .h(px(tk::CONTROL_H))
            .px(px(S3 - 1.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .text_size(px(tk::T13))
            .font_weight(FontWeight::SEMIBOLD)
            .when(selected, |d| d.bg(rgb(tk::selected())).text_color(rgb(tk::on_selected())))
            .when(!selected, |d| d.text_color(rgb(tk::text_soft())).hover(|d| d.bg(rgb(tk::raised())).text_color(rgb(tk::text())))),
    )
    .child(label.into())
}

/// A row of pill tabs (panel tabs, library filters).
pub fn pill_tabs(id: impl Into<ElementId>, items: Vec<(SharedString, bool, OnClick)>) -> Div {
    let id: ElementId = id.into();
    let mut row = div().flex().flex_wrap().items_center().gap(px(2.));
    for (i, (label, selected, on)) in items.into_iter().enumerate() {
        row = row.child(pill(ElementId::NamedChild(std::sync::Arc::new(id.clone()), format!("tab{i}").into()), label, selected).on_click(move |e, w, cx| on(e, w, cx)));
    }
    row
}

/// A row of pill tabs that fill the width (the settings panel's tabs): each as wide as its
/// label, sharing what's left, so a long label like "Captions" never runs into the next.
pub fn pill_tabs_fill(id: impl Into<ElementId>, items: Vec<(SharedString, bool, OnClick)>) -> Div {
    let id: ElementId = id.into();
    let mut row = div().flex().w_full().items_center().gap(px(2.));
    for (i, (label, selected, on)) in items.into_iter().enumerate() {
        row = row.child(
            pill(ElementId::NamedChild(std::sync::Arc::new(id.clone()), format!("tab{i}").into()), label, selected)
                .flex_auto()
                .min_w_0()
                .px(px(2.))
                .on_click(move |e, w, cx| on(e, w, cx)),
        );
    }
    row
}

/// A chip: a small pill, card with an edge when off, violet when on.
#[allow(dead_code)] // part of the shared set; not every window uses it
pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, selected: bool) -> Stateful<Div> {
    focusable(
        div()
            .id(id)
            .h(px(28.))
            .px(px(S3))
            .flex()
            .items_center()
            .rounded_full()
            .cursor_pointer()
            .text_size(px(tk::T11))
            .font_weight(FontWeight::SEMIBOLD)
            .when(selected, |d| d.bg(rgb(tk::selected())).text_color(rgb(tk::on_selected())))
            .when(!selected, |d| d.bg(rgb(tk::card())).border_1().border_color(hairline()).text_color(rgb(tk::text_soft())).hover(|d| d.bg(rgb(tk::raised())).text_color(rgb(tk::text())))),
    )
    .child(label.into())
}

/// A segmented control: equal segments in a card track; the selected one is a violet pill.
pub fn segmented(id: impl Into<ElementId>, items: Vec<(SharedString, bool, OnClick)>) -> Div {
    segmented_opt(id, items.into_iter().map(|(l, s, on)| (l, s, Some(on))).collect())
}

/// `segmented` where a segment without a handler is shown disabled (dimmed, not clickable).
pub fn segmented_opt(id: impl Into<ElementId>, items: Vec<(SharedString, bool, Option<OnClick>)>) -> Div {
    let id: ElementId = id.into();
    let many = items.len() > 3;
    let mut track = div().flex().w_full().overflow_hidden().p(px(3.)).gap(px(2.)).rounded_full().bg(rgb(tk::card())).border_1().border_color(hairline());
    for (i, (label, selected, on)) in items.into_iter().enumerate() {
        let enabled = on.is_some();
        let seg = div()
            .id(ElementId::NamedChild(std::sync::Arc::new(id.clone()), format!("seg{i}").into()))
            .when(many, |d| d.flex_auto().px(px(S1)))
            .when(!many, |d| d.flex_1().min_w_0().px(px(S2)))
            .h(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .text_size(px(if many { tk::T11 } else { tk::T13 }))
            .font_weight(FontWeight::SEMIBOLD)
            .when(selected, |d| d.bg(rgb(tk::selected())).text_color(rgb(tk::on_selected())))
            .when(!selected && enabled, |d| d.cursor_pointer().text_color(rgb(tk::text_soft())).hover(|d| d.bg(rgb(tk::raised())).text_color(rgb(tk::text()))))
            .when(!enabled, |d| d.text_color(rgb(tk::text_faint())).opacity(0.6));
        let seg = if enabled { focusable(seg) } else { seg };
        let seg = seg.child(div().truncate().child(label));
        track = track.child(match on {
            Some(on) => seg.on_click(move |e, w, cx| on(e, w, cx)),
            None => seg,
        });
    }
    track
}

// ---------- slider ----------

/// Width the fill never shrinks below, so the handle stays visible at the minimum.
const SLIDER_MIN_FILL: f32 = 28.0;

/// A slider as one tall field: a light track that fills from the left as the value grows,
/// with a white handle line at the fill's edge; the label sits on the left and the value
/// on the right, over both. Press anywhere and drag. `on_bounds` receives the field's
/// bounds each frame; turn a pointer x into a fraction with `slider_fraction`.
pub fn slider(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    fraction: f32,
    active: bool,
    on_bounds: impl Fn(gpui_kit::Bounds<gpui_kit::Pixels>) + 'static,
) -> Stateful<Div> {
    let f = fraction.clamp(0.0, 1.0);
    div()
        .id(id)
        .group("slider")
        .relative()
        .h(px(SLIDER_H))
        .w_full()
        .overflow_hidden()
        .rounded(px(R_CONTROL + 2.0))
        .bg(tk::slider_track())
        .cursor_ew_resize()
        .child(gpui_kit::canvas(move |b, _, _| on_bounds(b), |_, _, _, _| {}).absolute().size_full())
        // The fill, with its handle just inside the edge.
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(gpui_kit::relative(f))
                .min_w(px(SLIDER_MIN_FILL))
                .rounded(px(R_CONTROL + 2.0))
                .bg(tk::slider_fill(active))
                .group_hover("slider", |d| d.bg(tk::slider_fill(true)))
                .child(
                    div()
                        .absolute()
                        .right(px(8.))
                        .top(px(SLIDER_H * 0.28))
                        .bottom(px(SLIDER_H * 0.28))
                        .w(px(3.))
                        .rounded_full()
                        .bg(rgb(tk::WHITE)),
                ),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_between()
                .px(px(S4))
                .gap(px(S3))
                .child(div().min_w_0().truncate().text_size(px(tk::T15)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::text_soft())).child(label.into()))
                .child(div().flex_none().text_size(px(tk::T15)).font_weight(FontWeight::BOLD).text_color(rgb(tk::text())).font_features(tnum()).child(value.into())),
        )
}

/// Slider field height.
pub const SLIDER_H: f32 = 52.0;

/// Pointer x → 0..=1 along a slider whose bounds are `b`.
pub fn slider_fraction(b: gpui_kit::Bounds<gpui_kit::Pixels>, x: gpui_kit::Pixels) -> f32 {
    let w = f32::from(b.size.width);
    if w <= 0.0 {
        return 0.0;
    }
    ((f32::from(x) - f32::from(b.origin.x)) / w).clamp(0.0, 1.0)
}

// ---------- input ----------

/// The look of a text field shell (inputs, search): card fill, 12 px radius, line edge.
#[allow(dead_code)] // part of the shared set; not every window uses it
pub fn input_shell() -> Div {
    div().h(px(tk::CONTROL_H + 4.0)).px(px(S3)).flex().items_center().gap(px(S2)).rounded(px(R_CONTROL)).bg(rgb(tk::card())).border_1().border_color(hairline())
}

// ---------- floating surfaces ----------

/// A floating card: card color, 20 px radius, a 1 px line, no shadow.
pub fn card() -> Div {
    div().rounded(px(R_PANEL)).bg(rgb(tk::card())).border_1().border_color(hairline()).text_color(rgb(tk::text()))
}

/// The spring-in of the `i`-th floating card when a screen opens (a plain fade under
/// Reduce motion).
pub fn card_in(i: usize) -> gpui_kit::Animation {
    let delay = tk::CARD_STAGGER_MS * i as u64;
    gpui_kit::Animation::new(tk::motion(tk::CARD_IN_MS + delay)).with_easing(move |t| {
        let total = (tk::CARD_IN_MS + delay) as f32;
        let start = delay as f32 / total;
        spring_out(((t - start) / (1.0 - start)).clamp(0.0, 1.0))
    })
}

/// A critically damped spring's step response (0 → 1, no overshoot past ~2 %).
pub fn spring_out(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0) * 6.0;
    (1.0 - (1.0 + x) * (-x).exp()).min(1.0) / (1.0 - 7.0 * (-6.0f32).exp())
}

/// Applies `card_in(i)`: rises 12 px and fades in (fade only under Reduce motion).
pub fn spring_in(id: impl Into<ElementId>, i: usize, el: Div) -> gpui_kit::AnimationElement<Div> {
    let reduced = tk::reduce_motion();
    el.with_animation(id, card_in(i), move |el, t| {
        let el = el.opacity(t.clamp(0.0, 1.0));
        if reduced { el } else { el.mt(px((1.0 - t) * 12.0)) }
    })
}

/// A floating surface over other content: card, 20 px radius, a line edge and the soft shadow.
pub fn popover() -> Div {
    div().rounded(px(R_PANEL)).bg(rgb(tk::card())).border_1().border_color(hairline()).shadow(float_shadow()).text_color(rgb(tk::text()))
}

/// Kept for the call sites that wrap their body in a floating card.
pub fn bezel(_outer_radius: f32, _pad: f32, inner: impl IntoElement) -> Div {
    popover().overflow_hidden().child(inner)
}

/// One row of a popover menu.
pub fn menu_item(id: impl Into<ElementId>, icon: Option<gpui_kit::component::Icon>, label: impl Into<SharedString>) -> Stateful<Div> {
    focusable(
        div()
            .id(id)
            .h(px(tk::BUTTON_H - 4.0))
            .px(px(S3))
            .flex()
            .items_center()
            .gap(px(S3))
            .rounded(px(R_CONTROL))
            .cursor_pointer()
            .text_size(px(tk::T15))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(tk::text()))
            .hover(|d| d.bg(rgb(tk::raised()))),
    )
    .children(icon.map(|i| i.size(px(tk::ICON)).text_color(rgb(tk::text_soft()))))
    .child(label.into())
}

/// A destructive menu row (Delete): red label and icon, a red wash on hover.
pub fn danger_menu_item(id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>) -> Stateful<Div> {
    focusable(
        div()
            .id(id)
            .h(px(tk::BUTTON_H - 4.0))
            .px(px(S3))
            .flex()
            .items_center()
            .gap(px(S3))
            .rounded(px(R_CONTROL))
            .cursor_pointer()
            .text_size(px(tk::T15))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(tk::error()))
            .hover(|d| d.bg(tk::alpha(tk::error(), 0.14))),
    )
    .child(icon.size(px(tk::ICON)).text_color(rgb(tk::error())))
    .child(label.into())
}

/// A menu: a popover with rows.
pub fn menu(width: f32) -> Div {
    popover().w(px(width)).p(px(S2)).flex().flex_col().gap(px(2.))
}

/// A keyboard shortcut chip.
pub fn kbd(text: impl Into<SharedString>) -> Div {
    div()
        .px(px(6.))
        .h(px(22.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .bg(rgb(tk::raised()))
        .border_1()
        .border_color(hairline())
        .text_size(px(tk::T11))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(tk::text()))
        .child(text.into())
}

/// A shortcut row: what it does, and the keys.
pub fn shortcut(what: &'static str, keys: impl Into<SharedString>) -> Div {
    div().flex().items_center().justify_between().gap(px(S4)).child(div().text_size(px(tk::T13)).text_color(rgb(tk::text())).child(what)).child(kbd(keys))
}

/// A short notice pill (toasts): card, pill radius, the soft shadow.
pub fn toast_pill() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(S3))
        .pl(px(S4))
        .pr(px(S2))
        .h(px(44.))
        .rounded_full()
        .bg(rgb(tk::card()))
        .border_1()
        .border_color(hairline())
        .shadow(float_shadow())
        .text_size(px(tk::T13))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(tk::text()))
}

/// A toast anchored to the bottom centre of its parent, sliding in.
pub fn toast_layer(id: impl Into<ElementId>, pill: Div) -> Div {
    div().absolute().bottom(px(S6)).left_0().right_0().flex().justify_center().child(
        pill.with_animation(id, gpui_kit::Animation::new(tk::motion(tk::TOAST_MS)).with_easing(ease_out), |el, t| el.opacity(t).mb(px((1.0 - t) * -8.0))),
    )
}

/// A modal dialog over a scrim: title, a sentence, and its actions (confirm last).
pub fn dialog(title: impl Into<SharedString>, body: impl Into<SharedString>, actions: Vec<Button>, on_dismiss: OnClick) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        // Modal: the dim takes every click, hover and scroll, so nothing behind it reacts.
        .child(div().id("dialog-scrim").absolute().inset_0().occlude().bg(tk::scrim(0.6)).on_click(move |e, w, cx| on_dismiss(e, w, cx)))
        .child(
            popover()
                .bg(rgb(tk::surface()))
                .occlude()
                .w(px(400.))
                .p(px(S6))
                .flex()
                .flex_col()
                .gap(px(S3))
                .child(div().text_size(px(tk::T18)).font_weight(FontWeight::BOLD).child(title.into()))
                .child(div().text_size(px(tk::T13)).line_height(px(20.)).text_color(rgb(tk::text_soft())).child(body.into()))
                .child(div().pt(px(S3)).flex().justify_end().gap(px(S2)).children(actions))
                .with_animation("dialog-in", enter(), |el, t| el.opacity(t)),
        )
}

// ---------- swatch ----------

/// Corner radius for an image inside a `swatch` (inside its 1 px edge). Images aren't
/// clipped by a parent's rounded corners, so they round themselves to this.
pub const SWATCH_FILL_R: f32 = R_CONTROL - 1.0;

/// A picture stretched to exactly fill its box, corners rounded to `radius`. Use it (or
/// `image_cover`) where the box's shape differs from the picture's: `img` keeps the picture's
/// aspect ratio even when given a size, so it grows past the box and its bottom corners get
/// clipped square.
pub fn image_fill(image: std::sync::Arc<gpui_kit::RenderImage>, radius: f32) -> impl IntoElement {
    image_fit(image, radius, ObjectFit::Fill)
}

/// Like `image_fill`, but the picture keeps its shape: it covers the box, centered, and what
/// doesn't fit is cropped.
pub fn image_cover(image: std::sync::Arc<gpui_kit::RenderImage>, radius: f32) -> impl IntoElement {
    image_fit(image, radius, ObjectFit::Cover)
}

fn image_fit(image: std::sync::Arc<gpui_kit::RenderImage>, radius: f32, fit: ObjectFit) -> impl IntoElement {
    gpui_kit::canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let picture = fit.get_bounds(b, image.size(0));
            let _ = window.paint_image(b, picture, gpui_kit::Corners::all(px(radius)), image.clone(), 0, false);
        },
    )
    .size_full()
}

/// A color or gradient swatch: 12 px radius; selected gets a 2 px violet outline with a 2 px
/// gap, concentric with the swatch. `fill` is the swatch's own content (a color, or an image
/// rounded to `SWATCH_FILL_R`).
pub fn swatch(id: impl Into<ElementId>, selected: bool, fill: impl IntoElement) -> Stateful<Div> {
    focusable(
        div()
            .id(id)
            .p(px(2.))
            .rounded(px(R_CONTROL + 4.0))
            .border_2()
            .border_color(if selected { gpui_kit::Hsla::from(rgb(tk::selected())) } else { tk::ink(0.0) })
            .cursor_pointer()
            .hover(|d| d.border_color(if selected { rgb(tk::selected()).into() } else { hairline() })),
    )
    .child(div().size_full().rounded(px(R_CONTROL)).overflow_hidden().border_1().border_color(tk::ink(0.08)).child(fill))
}

/// A skeleton placeholder: a flat raised rectangle (no shimmer).
#[allow(dead_code)] // part of the shared set; not every window uses it
pub fn skeleton() -> Div {
    div().bg(rgb(tk::raised()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_is_monotonic_and_settles() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        let mut last = 0.0;
        for i in 1..=20 {
            let v = ease_out(i as f32 / 20.0);
            assert!(v >= last);
            last = v;
        }
        assert!(ease_out(0.5) > 0.9);
    }

    #[test]
    fn card_spring_settles_without_overshoot() {
        assert!(spring_out(0.0).abs() < 1e-6);
        assert!((spring_out(1.0) - 1.0).abs() < 1e-4);
        let mut last = 0.0;
        for i in 0..=50 {
            let v = spring_out(i as f32 / 50.0);
            assert!(v >= last - 1e-6 && v <= 1.0 + 1e-6);
            last = v;
        }
    }
}
