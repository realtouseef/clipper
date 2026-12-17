//! Shared components for every window: the hero band and its tiles, page headers, setting
//! rows, buttons, pill tabs, segmented control, chips, switch, slider, popover, toast, dialog
//! and swatch. Every value comes from `theme` tokens; views compose these instead of styling
//! raw divs.
//!
//! Rules carried here so views can't drift: one orange pill per screen (`primary_button`, dark
//! ink on it), outlined secondary pills, small gray pills inside rows; a selected tab is the
//! light pill, a selected card gets a 2 px orange edge; surfaces are flat, only popovers and
//! the tool pill get the soft shadow.

use gpui_kit::base::{Interpolate, Switch as BaseSwitch, SwitchThumb, SwitchTrack, spring};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, Size};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClickEvent, Div, ElementId, FontWeight, Hsla, ObjectFit, Refineable, SharedString, Stateful, StyleRefinement, Window, div, img, px, rgb};
use std::rc::Rc;

use crate::{motion, theme as tk};

pub use crate::theme::{R_CONTROL, R_PANEL, R_TILE, S1, S2, S3, S4, S5, S6, S7, S8};

/// Floating panels and dialogs.
pub const R_LG: f32 = tk::R_PANEL;

/// Dividers.
pub fn hairline() -> Hsla {
    rgb(tk::line()).into()
}

/// The edge of outlined buttons, inputs and floating surfaces.
pub fn hairline_strong() -> Hsla {
    rgb(tk::line_strong()).into()
}

/// Selected background for list rows and tools: the accent fill.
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

fn ring(color: u32, spread: f32, inset: bool) -> gpui_kit::BoxShadow {
    gpui_kit::BoxShadow { color: rgb(color).into(), offset: gpui_kit::point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(spread), inset }
}

/// Keyboard focus ring: 2 px orange with a 2 px gap. A shadow fills its whole shape, and the
/// later one is on top: the gap has to come second, or a control without a fill turns orange
/// all over, as if it were selected.
pub fn focus_ring() -> Vec<gpui_kit::BoxShadow> {
    vec![ring(tk::accent(), 4.0, false), ring(tk::void(), 2.0, false)]
}

/// The focus ring along the inside of the edge, for a control with no room around it.
fn focus_ring_inside() -> Vec<gpui_kit::BoxShadow> {
    vec![ring(tk::accent(), 2.0, true)]
}

/// Makes a custom control reachable by Tab and activatable by Return/Space, with the focus ring,
/// and dims it while it's pressed. (One with controls inside it takes the press back with
/// `.active(|s| s)`: they'd dim it too.)
pub fn focusable(el: Stateful<Div>) -> Stateful<Div> {
    el.tab_index(0).focus_visible(|s| s.shadow(focus_ring())).active(|s| s.opacity(tk::PRESSED))
}

/// A text field has the keyboard, so plain keys are typing and must not fire shortcuts.
/// Key handlers on a window's root see every unbound key the field doesn't stop (letters,
/// space), so they ask this first.
pub fn typing(window: &Window) -> bool {
    window.context_stack().iter().any(|c| c.contains("Input"))
}

// ---------- text ----------

/// A section title: 20, medium, sentence case.
pub fn heading(text: impl Into<SharedString>) -> Div {
    div().font_family(tk::display()).text_size(px(tk::T20)).line_height(px(26.)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::text())).child(text.into())
}

/// A hero headline: semibold, tight. One line per `\n`.
pub fn headline(text: impl Into<SharedString>, size: f32) -> Div {
    let text: SharedString = text.into();
    div()
        .flex()
        .flex_col()
        .font_family(tk::display())
        .text_size(px(size))
        .line_height(px((size * tk::HEADLINE_LEADING).round()))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(tk::WHITE))
        .children(text.lines().map(|l| div().child(l.to_string())).collect::<Vec<_>>())
}

/// Small label above a control or a group of cards.
pub fn eyebrow(text: impl Into<SharedString>) -> Div {
    div().text_size(px(tk::T13)).text_color(rgb(tk::text_soft())).child(text.into())
}

/// Explanatory text under controls (kept to about 60 characters a line).
pub fn hint(text: impl Into<SharedString>) -> Div {
    div().max_w(px(60.0 * 6.2)).text_size(px(tk::T12)).line_height(px(17.)).text_color(rgb(tk::text_soft())).child(text.into())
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
                .children(value.map(|v| div().text_size(px(tk::T13)).text_color(rgb(tk::text())).child(v))),
        )
        .child(control)
}

/// A settings section: its label, then its body on a card. Panels are stacks of these (never
/// boxes inside boxes).
pub fn section(title: impl Into<SharedString>, _first: bool, body: impl IntoElement) -> Div {
    div().flex().flex_col().gap(px(S2 + 2.0)).child(eyebrow(title)).child(card().p(px(S4)).child(body))
}

/// A thin vertical divider between groups in a bar.
pub fn vdivider(h: f32) -> Div {
    div().w(px(1.)).h(px(h)).flex_none().bg(hairline())
}

/// The `tnum` OpenType feature: digits of equal width, so timecodes don't jitter.
pub fn tnum() -> gpui_kit::FontFeatures {
    gpui_kit::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

// ---------- buttons ----------

pub type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Kit buttons take their label size (14 px) and icon size (16 px) from a medium button;
/// height and padding come from the caller's style.
pub fn sized(b: Button) -> Button {
    b.with_size(Size::Medium)
}

/// An icon-only kit button: the icon draws at `tk::ICON` (the kit uses 0.75 of the size).
fn icon_sized(b: Button) -> Button {
    b.with_size(px(tk::ICON / 0.75))
}

/// A solid custom fill: resting, hover and pressed, and the color of its text and icon. (The
/// kit's custom variant rests at a 20 % wash, so the fill is also set on the button; don't
/// use it on a button that can be disabled without clearing `bg`.)
fn solid(b: Button, fill: u32, hover: u32, active: u32, fg: u32, cx: &App) -> Button {
    let c = |h: u32| -> Hsla { rgb(h).into() };
    b.custom(ButtonCustomVariant::new(cx).color(c(fill)).foreground(c(fg)).hover(c(hover)).active(c(active))).bg(c(fill))
}

/// The primary action: an orange pill with dark ink, 44 px. At most one per screen (Record,
/// Export, a dialog's confirm).
pub fn primary_button(id: impl Into<ElementId>) -> Button {
    sized(Button::new(id)).cursor_pointer().primary().rounded_full().h(px(tk::BUTTON_H)).px(px(S5)).gap(px(S2)).font_weight(FontWeight::SEMIBOLD)
}

/// A secondary pill: transparent with an edge.
pub fn secondary_button(id: impl Into<ElementId>) -> Button {
    sized(Button::new(id))
        .cursor_pointer()
        .secondary()
        .rounded_full()
        .h(px(tk::BUTTON_M))
        .px(px(S4))
        .gap(px(S2))
        .border_1()
        .border_color(hairline_strong())
        .font_weight(FontWeight::MEDIUM)
}

/// The secondary pill on the hero band: white text, a brown edge, as tall as the primary.
pub fn hero_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let v = ButtonCustomVariant::new(cx).color(gpui_kit::transparent_black()).foreground(rgb(tk::WHITE).into()).hover(rgb(tk::hero_chip()).into()).active(rgb(tk::hero_line()).into());
    sized(Button::new(id))
        .cursor_pointer()
        .custom(v)
        .rounded_full()
        .h(px(tk::BUTTON_H))
        .px(px(S5))
        .gap(px(S2))
        .border_1()
        .border_color(rgb(tk::hero_line()))
        .font_weight(FontWeight::MEDIUM)
}

/// No edge or fill: soft text, the raised fill on hover.
pub fn ghost_button(id: impl Into<ElementId>) -> Button {
    sized(Button::new(id)).cursor_pointer().ghost().rounded_full().h(px(tk::BUTTON_M)).px(px(S4)).gap(px(S2)).text_color(rgb(tk::text_soft())).font_weight(FontWeight::MEDIUM)
}

/// The small gray pill at the end of a setting row ("Change"), 32 px.
pub fn small_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let c = |h: u32| -> Hsla { rgb(h).into() };
    let v = ButtonCustomVariant::new(cx).color(c(tk::raised())).foreground(c(tk::text())).hover(c(tk::pressed())).active(c(tk::line_strong()));
    sized(Button::new(id)).cursor_pointer().custom(v).bg(c(tk::raised())).rounded_full().h(px(tk::CONTROL_H)).px(px(S3 + 2.0)).text_size(px(tk::T13)).font_weight(FontWeight::MEDIUM)
}

/// `small_button` that opens a list to pick from: the current choice, then a caret. Each item
/// is its label, whether it's the current one, and what picking it does.
pub fn picker(id: impl Into<ElementId>, label: impl Into<SharedString>, items: Vec<(SharedString, bool, OnClick)>, cx: &App) -> gpui_kit::AnyElement {
    use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
    let items = std::rc::Rc::new(items);
    small_button(id, cx).label(label).dropdown_caret(true).dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |menu, _, _| {
        (0..items.len()).fold(menu, |menu, i| {
            let all = items.clone();
            menu.item(PopupMenuItem::new(items[i].0.clone()).checked(items[i].1).on_click(move |e, w, cx| (all[i].2)(e, w, cx)))
        })
    })
    .into_any_element()
}

/// A setting as a card `w` wide: its name over the current choice; the card opens the list.
pub fn choice_card(id: impl Into<ElementId>, name: impl Into<SharedString>, value: impl Into<SharedString>, w: f32, items: Vec<(SharedString, bool, OnClick)>, cx: &App) -> gpui_kit::AnyElement {
    use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
    let c = |h: u32| -> Hsla { rgb(h).into() };
    let v = ButtonCustomVariant::new(cx).color(c(tk::card())).foreground(c(tk::text())).hover(c(tk::pressed())).active(c(tk::line_strong()));
    let (name, value): (SharedString, SharedString) = (name.into(), value.into());
    let items = std::rc::Rc::new(items);
    Button::new(id)
        .cursor_pointer()
        .custom(v)
        .bg(c(tk::card()))
        .rounded(px(R_TILE))
        .h(px(ROW_H))
        .w(px(w))
        .px(px(S3 + 2.0))
        .justify_start()
        .accessibility_label(format!("{name}: {value}"))
        .child(
            div()
                .w(px(w - 2.0 * (S3 + 2.0)))
                .flex()
                .flex_col()
                .items_start()
                .child(div().text_size(px(tk::T12)).line_height(px(17.)).text_color(rgb(tk::text_soft())).child(name))
                .child(div().text_size(px(tk::T14)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).child(value)),
        )
        .dropdown_menu_with_anchor(gpui_kit::Anchor::TopLeft, move |menu, _, _| {
            (0..items.len()).fold(menu, |menu, i| {
                let all = items.clone();
                menu.item(PopupMenuItem::new(items[i].0.clone()).checked(items[i].1).on_click(move |e, w, cx| (all[i].2)(e, w, cx)))
            })
        })
        .into_any_element()
}

/// A small choice drawn as an icon over its name; the current one has the orange edge.
pub fn icon_choice(id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>, selected: bool) -> Stateful<Div> {
    focusable(
        div()
            .id(id)
            .flex_1()
            .min_w_0()
            .min_h(px(70.))
            .py(px(S2 + 2.0))
            .px(px(S1))
            .rounded(px(R_CONTROL))
            .bg(rgb(tk::card()))
            .border_2()
            .border_color(if selected { Hsla::from(rgb(tk::accent())) } else { tk::ink(0.0) })
            .flex()
            .flex_col()
            .items_center()
            .gap(px(S1 + 2.0))
            .text_size(px(tk::T11))
            .line_height(px(14.))
            .text_center()
            .text_color(rgb(if selected { tk::text() } else { tk::text_soft() }))
            .cursor_pointer()
            .when(!selected, |d| d.hover(|d| d.bg(rgb(tk::pressed())))),
    )
    .child(icon.size(px(tk::ICON)))
    .child(label.into())
}

/// A dark pill over the hero brown or a picture ("Fit  ⌘0").
pub fn dark_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let c = |h: u32| -> Hsla { rgb(h).into() };
    let v = ButtonCustomVariant::new(cx).color(c(tk::void())).foreground(c(tk::text())).hover(c(tk::raised())).active(c(tk::line_strong()));
    sized(Button::new(id)).cursor_pointer().custom(v).bg(c(tk::void())).rounded_full().h(px(tk::CONTROL_H)).px(px(S3)).text_size(px(tk::T12)).font_weight(FontWeight::MEDIUM)
}

/// The small pill on a card (the card's own gray would swallow `small_button`): page color.
pub fn card_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let c = |h: u32| -> Hsla { rgb(h).into() };
    let v = ButtonCustomVariant::new(cx).color(c(tk::void())).foreground(c(tk::text())).hover(c(tk::pressed())).active(c(tk::line_strong()));
    sized(Button::new(id)).cursor_pointer().custom(v).bg(c(tk::void())).rounded_full().h(px(tk::CONTROL_H)).px(px(S3 + 2.0)).text_size(px(tk::T13)).font_weight(FontWeight::MEDIUM)
}

/// A light pill with dark ink ("Show in Finder", Undo on a toast), 32 px.
pub fn paper_button(id: impl Into<ElementId>, cx: &App) -> Button {
    solid(sized(Button::new(id)), tk::PAPER, tk::PAPER_PRESSED, tk::PAPER_PRESSED, tk::INK, cx).cursor_pointer().rounded_full().h(px(tk::CONTROL_H)).px(px(S3 + 2.0)).text_size(px(tk::T13)).font_weight(FontWeight::MEDIUM)
}

/// A destructive action (Delete, Remove, Discard): light red text on a faint wash that
/// deepens on hover.
pub fn danger_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let v = ButtonCustomVariant::new(cx)
        .color(tk::alpha(tk::error(), 0.10))
        .foreground(rgb(tk::error()).into())
        .hover(tk::alpha(tk::error(), 0.20))
        .active(tk::alpha(tk::error(), 0.28));
    sized(Button::new(id)).cursor_pointer().custom(v).rounded_full().h(px(tk::BUTTON_M)).px(px(S4)).gap(px(S2)).font_weight(FontWeight::MEDIUM)
}

/// A destructive confirm in a dialog: a deep solid pill with light text.
pub fn danger_solid_button(id: impl Into<ElementId>, _: &App) -> Button {
    sized(Button::new(id)).cursor_pointer().danger().rounded_full().h(px(tk::BUTTON_H)).px(px(S5)).gap(px(S2)).font_weight(FontWeight::SEMIBOLD)
}

/// Icon-only button size.
pub const ICON_BTN: f32 = 40.0;

/// A round icon-only button on the page (header, back): a gray disc with a tooltip (label
/// and shortcut).
pub fn disc_button(id: impl Into<ElementId>, icon: Icon, tip: impl Into<SharedString>, cx: &App) -> Button {
    let c = |h: u32| -> Hsla { rgb(h).into() };
    let v = ButtonCustomVariant::new(cx).color(c(tk::card())).foreground(c(tk::text())).hover(c(tk::pressed())).active(c(tk::line_strong()));
    icon_sized(Button::new(id)).cursor_pointer().custom(v).bg(c(tk::card())).rounded_full().size(px(ICON_BTN)).icon(icon).tooltip(tip)
}

/// `disc_button` on the hero band: a lighter brown disc with a white icon.
pub fn hero_disc_button(id: impl Into<ElementId>, icon: Icon, tip: impl Into<SharedString>, cx: &App) -> Button {
    let c = |h: u32| -> Hsla { rgb(h).into() };
    let v = ButtonCustomVariant::new(cx).color(c(tk::hero_chip())).foreground(c(tk::WHITE)).hover(c(tk::hero_line())).active(c(tk::hero_line()));
    icon_sized(Button::new(id)).cursor_pointer().custom(v).bg(c(tk::hero_chip())).rounded_full().size(px(ICON_BTN)).icon(icon).tooltip(tip)
}

/// Play or pause under the preview: the big orange disc. Space does the same from anywhere on
/// the page, so it isn't a Tab stop (a focused button would take Space a second time).
pub fn play_button(id: impl Into<ElementId>, playing: bool) -> Button {
    use crate::editor::icons;
    let (icon, tip) = if playing { (icons::pause(), "Pause  Space") } else { (icons::play_solid(), "Play  Space") };
    Button::new(id).with_size(px(tk::BUTTON_XL * 0.46 / 0.75)).cursor_pointer().primary().rounded_full().size(px(tk::BUTTON_XL)).icon(icon).tooltip(tip).tab_stop(false)
}

/// A pill in a page's toolbar (over the timeline): the card's gray, small text, then its
/// shortcut, dimmer.
pub fn tool_button(id: impl Into<ElementId>, label: impl Into<SharedString>, key: Option<&'static str>, cx: &App) -> Button {
    tool_pill(id, cx).px(px(S3)).gap(px(S1)).text_size(px(tk::T12)).label(label).children(key.map(|k| div().text_color(rgb(tk::text_faint())).child(k)))
}

/// `tool_button` with only an icon: a round one, with a tooltip.
pub fn tool_icon_button(id: impl Into<ElementId>, icon: Icon, tip: impl Into<SharedString>, cx: &App) -> Button {
    tool_pill(id, cx).with_size(px(14.0 / 0.75)).size(px(tk::CONTROL_H)).icon(icon).tooltip(tip)
}

fn tool_pill(id: impl Into<ElementId>, cx: &App) -> Button {
    let c = |h: u32| -> Hsla { rgb(h).into() };
    let v = ButtonCustomVariant::new(cx).color(c(tk::card())).foreground(c(tk::text())).hover(c(tk::pressed())).active(c(tk::line_strong()));
    sized(Button::new(id)).cursor_pointer().custom(v).bg(c(tk::card())).rounded_full().h(px(tk::CONTROL_H))
}

/// The toolbar pill that stands out from its neighbors: an orange edge and text, no fill.
pub fn outline_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let v = ButtonCustomVariant::new(cx)
        .color(gpui_kit::transparent_black())
        .foreground(rgb(tk::accent_soft()).into())
        .hover(tk::alpha(tk::accent(), 0.14))
        .active(tk::alpha(tk::accent(), 0.22));
    sized(Button::new(id)).cursor_pointer().custom(v).rounded_full().h(px(tk::CONTROL_H)).px(px(S3)).border_1().border_color(rgb(tk::accent())).text_size(px(tk::T12)).label(label)
}

/// A round icon-only button inside a bar, with no fill until hovered, with a tooltip.
pub fn icon_button(id: impl Into<ElementId>, icon: Icon, tip: impl Into<SharedString>) -> Button {
    icon_sized(Button::new(id)).cursor_pointer().ghost().rounded_full().size(px(ICON_BTN)).icon(icon).tooltip(tip)
}

/// A round icon-only button for deleting (trash), with a tooltip.
pub fn danger_icon_button(id: impl Into<ElementId>, icon: Icon, tip: impl Into<SharedString>, cx: &App) -> Button {
    let v = ButtonCustomVariant::new(cx)
        .color(gpui_kit::transparent_black())
        .foreground(rgb(tk::error()).into())
        .hover(tk::alpha(tk::error(), 0.16))
        .active(tk::alpha(tk::error(), 0.24));
    icon_sized(Button::new(id)).cursor_pointer().custom(v).rounded_full().size(px(ICON_BTN)).icon(icon).tooltip(tip)
}

/// What a round button over a picture means, said by its fill.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OnImage {
    /// Light with dark ink: open it to edit.
    Primary,
    /// Orange with dark ink: the highlighted action (Copy).
    Accent,
    /// Light with a check: just done (Copied).
    Done,
    /// Dark with a light icon: save it somewhere.
    Dark,
    /// Dark with a red icon: delete.
    Danger,
}

/// Size of a round button over a picture: a comfortable target on a small thumbnail.
pub const ON_IMAGE_BTN: f32 = tk::BUTTON_M;

/// A solid round icon button floating over the user's pixels (the screenshot cards). The
/// fill reads on any picture; a tight shadow edges it against a picture of the same color.
/// `busy` shows a spinner in place of the icon and ignores clicks.
pub fn image_button(
    id: impl Into<ElementId>,
    icon: Icon,
    tip: impl Into<SharedString>,
    tone: OnImage,
    busy: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let p = &tk::DARK;
    let (fill, fg) = match tone {
        OnImage::Primary | OnImage::Done => (tk::PAPER, tk::INK),
        OnImage::Accent => (p.accent, p.on_accent),
        OnImage::Dark => (p.void, p.text),
        OnImage::Danger => (p.void, p.error),
    };
    // Solid in every state (a translucent fill would let the picture through).
    let (hover, active) = match tone {
        OnImage::Primary | OnImage::Done => (tk::PAPER_PRESSED, tk::PAPER_PRESSED),
        OnImage::Accent => (p.accent_soft, p.accent),
        OnImage::Dark | OnImage::Danger => (p.pressed, p.line_strong),
    };
    let button = solid(icon_sized(Button::new(id)), fill, hover, active, fg, cx)
        .cursor_pointer()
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

/// One pill in a tab row or filter row: the light pill when selected.
pub fn pill(id: impl Into<ElementId>, label: impl Into<SharedString>, selected: bool) -> Stateful<Div> {
    focusable(
        div()
            .id(id)
            .h(px(tk::CONTROL_H))
            .px(px(S3 + 2.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .text_size(px(tk::T13))
            .when(selected, |d| d.bg(rgb(tk::PAPER)).text_color(rgb(tk::INK)).font_weight(FontWeight::SEMIBOLD))
            .when(!selected, |d| d.text_color(rgb(tk::text_soft())).hover(|d| d.text_color(rgb(tk::text())))),
    )
    .child(label.into())
}

/// How a row of choices is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    /// Pills in a track, as wide as their labels.
    Tabs,
    /// `Tabs` with the orange pill.
    Accent,
    /// Smaller pills, in a track that wraps onto a second line.
    Wrap,
    /// Segments that share the track's width.
    Segments,
}

/// A row of choices with one picked: `pill_tabs`, `wrap_tabs`, `accent_tabs` and `segmented`.
/// The pill slides to the one you pick (`motion::glide`). Styles set on it go to the track.
#[derive(IntoElement)]
pub struct Choices {
    id: ElementId,
    row: Row,
    items: Vec<(SharedString, bool, Option<OnClick>)>,
    style: StyleRefinement,
}

impl Styled for Choices {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

fn choices(id: impl Into<ElementId>, row: Row, items: Vec<(SharedString, bool, Option<OnClick>)>) -> Choices {
    Choices { id: id.into(), row, items, style: StyleRefinement::default() }
}

fn all_on(items: Vec<(SharedString, bool, OnClick)>) -> Vec<(SharedString, bool, Option<OnClick>)> {
    items.into_iter().map(|(l, s, on)| (l, s, Some(on))).collect()
}

/// A row of pill tabs (library filters, resolution).
pub fn pill_tabs(id: impl Into<ElementId>, items: Vec<(SharedString, bool, OnClick)>) -> Choices {
    choices(id, Row::Tabs, all_on(items))
}

/// `pill_tabs` for a narrow column: smaller pills in a track that wraps onto a second line.
pub fn wrap_tabs(id: impl Into<ElementId>, items: Vec<(SharedString, bool, OnClick)>) -> Choices {
    choices(id, Row::Wrap, all_on(items))
}

/// `pill_tabs` with the orange selected pill: the choice the whole screen turns on (the
/// recording's format).
pub fn accent_tabs(id: impl Into<ElementId>, items: Vec<(SharedString, bool, OnClick)>) -> Choices {
    choices(id, Row::Accent, all_on(items))
}

/// A segmented control: segments in a dark track, equal unless a label needs more; the
/// selected one is the light pill.
pub fn segmented(id: impl Into<ElementId>, items: Vec<(SharedString, bool, OnClick)>) -> Choices {
    choices(id, Row::Segments, all_on(items))
}

/// `segmented` where a segment without a handler is shown disabled (dimmed, not clickable).
pub fn segmented_opt(id: impl Into<ElementId>, items: Vec<(SharedString, bool, Option<OnClick>)>) -> Choices {
    choices(id, Row::Segments, items)
}

impl RenderOnce for Choices {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (row, n) = (self.row, self.items.len());
        let many = n > 3;
        let picked = self.items.iter().position(|i| i.1);
        let (places, sliding) = motion::glide((self.id.clone(), "pill"), picked, n, window, cx);
        // Each part writes down where it's drawn, for the pill to slide to.
        let measure = |i: usize| {
            let places = places.clone();
            gpui_kit::canvas(
                move |b, _, _| {
                    if let Some(p) = places.borrow_mut().get_mut(i) {
                        *p = b;
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        };
        let (fill, ink) = if row == Row::Accent { (tk::accent(), tk::on_accent()) } else { (tk::PAPER, tk::INK) };
        let size = match row {
            Row::Tabs | Row::Accent => tk::T13,
            Row::Wrap => tk::T12,
            Row::Segments if many => tk::T12,
            Row::Segments => tk::T13,
        };
        let labels: Vec<SharedString> = self.items.iter().map(|i| i.0.clone()).collect();
        let parts = self.items.into_iter().enumerate().map(|(i, (label, selected, on))| {
            let enabled = on.is_some();
            // While the pill is on its way, the label it's going to waits in its resting color.
            let lit = selected && sliding.is_none();
            let part = div()
                .id(ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), format!("tab{i}").into()))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .text_size(px(size))
                .map(|d| match row {
                    Row::Tabs => d.flex_none().h(px(tk::CONTROL_H)).px(px(S3 + 2.0)),
                    Row::Accent => d.flex_none().h(px(36.)).px(px(S4)),
                    Row::Wrap => d.flex_none().h(px(tk::CONTROL_H)).px(px(S3)),
                    Row::Segments if many => d.flex_auto().h(px(28.)).px(px(S1)),
                    Row::Segments => d.flex_1().h(px(28.)).px(px(S1 + 2.0)),
                })
                .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
                .when(lit, |d| d.bg(rgb(fill)).text_color(rgb(ink)))
                .when(!lit && enabled, |d| d.text_color(rgb(tk::text_soft())))
                .when(enabled, |d| focusable(d.cursor_pointer()))
                .when(!selected && enabled, |d| d.hover(|d| d.text_color(rgb(tk::text()))))
                .when(!enabled, |d| d.text_color(rgb(tk::text_faint())).opacity(0.6))
                // A segment has no room around it for the ring.
                .when(enabled && row == Row::Segments, |d| d.focus_visible(|s| s.shadow(focus_ring_inside())))
                // Cut short, a label would count as needing no room, and the segments would stay equal.
                .child(div().when(row == Row::Segments, |d| if many { d.truncate() } else { d.whitespace_nowrap() }).child(label))
                .child(measure(i + 1));
            match on {
                Some(on) => part.on_click(move |e, w, cx| on(e, w, cx)),
                None => part,
            }
        });
        // The pill on its way. It carries every label in its own color and shows the ones it's
        // over, so the color changes exactly at its edge.
        let pill = sliding.map(|at| {
            let places = places.borrow();
            let origin = places.first().map_or(at.origin, |row| row.origin) + at.origin;
            div()
                .absolute()
                .left(at.origin.x)
                .top(at.origin.y)
                .w(at.size.width)
                .h(at.size.height)
                .overflow_hidden()
                .rounded_full()
                .bg(rgb(fill))
                .text_color(rgb(ink))
                .text_size(px(size))
                .font_weight(FontWeight::SEMIBOLD)
                .children(labels.into_iter().zip(places.iter().skip(1)).map(|(label, b)| {
                    let p = b.origin - origin;
                    div().absolute().left(p.x).top(p.y).w(b.size.width).h(b.size.height).flex().items_center().justify_center().whitespace_nowrap().child(label)
                }))
        });
        let mut track = div()
            .relative()
            .flex()
            .map(|d| match row {
                Row::Tabs | Row::Accent => d.flex_none().items_center().gap(px(S1)).p(px(S1)).rounded_full().bg(rgb(tk::card())),
                Row::Wrap => d.flex_wrap().gap(px(2.)).p(px(S1)).rounded(px(R_PANEL)).bg(rgb(tk::card())),
                Row::Segments => d.w_full().overflow_hidden().p(px(3.)).gap(px(2.)).rounded_full().bg(rgb(tk::void())),
            })
            .children(parts)
            .child(measure(0))
            .children(pill);
        track.style().refine(&self.style);
        track
    }
}

/// A choice pill: the card's gray when off, the light pill when on.
#[allow(dead_code)] // part of the shared set; not every window uses it
pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, selected: bool) -> Stateful<Div> {
    focusable(
        div()
            .id(id)
            .h(px(30.))
            .px(px(S3))
            .flex()
            .items_center()
            .rounded_full()
            .cursor_pointer()
            .text_size(px(tk::T12))
            .when(selected, |d| d.bg(rgb(tk::PAPER)).text_color(rgb(tk::INK)).font_weight(FontWeight::SEMIBOLD))
            .when(!selected, |d| d.bg(rgb(tk::void())).text_color(rgb(tk::text_soft())).hover(|d| d.bg(rgb(tk::pressed())).text_color(rgb(tk::text())))),
    )
    .child(label.into())
}

/// A status tag on a card: a small dark pill, with a dot when it has a state.
pub fn tag(label: impl Into<SharedString>, dot: Option<u32>) -> Div {
    div()
        .h(px(26.))
        .px(px(S3))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .rounded_full()
        .bg(rgb(tk::void()))
        .text_size(px(tk::T12))
        .text_color(rgb(tk::text()))
        .children(dot.map(|c| div().size(px(6.)).rounded_full().bg(rgb(c))))
        .child(label.into())
}

// ---------- switch ----------

type OnToggle = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// The kit's switch in this app's shape: a 46 × 28 orange track with a dark thumb when on,
/// gray with a light gray thumb when off (the kit's own draws one thumb color for both). With
/// a label it fills the row: label on the left, switch on the right.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    checked: bool,
    disabled: bool,
    label: Option<SharedString>,
    name: Option<SharedString>,
    on_click: Option<OnToggle>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), checked: false, disabled: false, label: None, name: None, on_click: None }
    }

    pub fn checked(mut self, on: bool) -> Self {
        self.checked = on;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// What a screen reader calls a switch drawn without its own label.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const W: f32 = 46.0;
        const H: f32 = 28.0;
        const THUMB: f32 = 22.0;
        const IN: f32 = 3.0;
        let on = self.checked;
        let x = spring(
            (self.id.clone(), "thumb"),
            px(if on { W - THUMB - IN * 2.0 } else { 0.0 }),
            cx.theme().motion_tokens().spring_move,
            window,
            cx,
        );
        // The colors follow the thumb: one movement, whichever way it's going.
        let far = (f32::from(x) / (W - THUMB - IN * 2.0)).clamp(0.0, 1.0);
        let between = |off: u32, on: u32| Hsla::from(rgb(off)).interpolate(&rgb(on).into(), far);
        let (track, thumb) = (between(tk::line_strong(), tk::accent()), between(tk::text_soft(), tk::on_accent()));
        let name = self.name.or_else(|| self.label.clone());
        let labelled = self.label.is_some();
        BaseSwitch::new(self.id.clone())
            .checked(on)
            .disabled(self.disabled)
            .when_some(name, |s, n| s.accessibility_label(n))
            .when_some(self.on_click, |s, f| s.on_change(move |next, _, window, cx| f(&next, window, cx)))
            .flex()
            .items_center()
            .gap(px(S3))
            .when(labelled, |s| s.w_full().justify_between().min_h(px(H)))
            .when(!labelled, |s| s.flex_none())
            .when(!self.disabled, |s| s.cursor_pointer())
            .when(self.disabled, |s| s.opacity(0.5))
            .rounded_full()
            .focus_visible(|s| s.shadow(focus_ring()))
            .when_some(self.label, |s, l| s.child(div().min_w_0().text_size(px(tk::T14)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::text())).child(l)))
            .child(
                SwitchTrack::new((self.id, "track"))
                    .checked(on)
                    .w(px(W))
                    .h(px(H))
                    .flex_none()
                    .flex()
                    .items_center()
                    .rounded_full()
                    .p(px(IN))
                    .bg(track)
                    .child(SwitchThumb::new(on).rounded_full().size(px(THUMB)).left(x).bg(thumb)),
            )
    }
}

// ---------- slider ----------

/// Width the fill never shrinks below, so the handle stays visible at the minimum.
const SLIDER_MIN_FILL: f32 = 14.0;

/// A slider as one tall field: a dark track that fills from the left as the value grows,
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
    slider_sized((tk::ASIDE_W - 2.0 * tk::S7, SLIDER_H), id, label, value, fraction, active, on_bounds).w_full()
}

/// `slider` at another size (the width only places the handle: the caller may stretch it).
pub fn slider_sized(
    (w, h): (f32, f32),
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    fraction: f32,
    active: bool,
    on_bounds: impl Fn(gpui_kit::Bounds<gpui_kit::Pixels>) + 'static,
) -> Stateful<Div> {
    let f = fraction.clamp(0.0, 1.0);
    let label: SharedString = label.into();
    // The handle would cross the label at low values: it steps back there. (Widths are
    // estimates for a slider in the right column; a miss only dims it a little early.)
    let handle_x = f * w - 11.0;
    let over_label = handle_x > 11.0 && handle_x < S4 + 4.0 + label.chars().count() as f32 * 7.8;
    div()
        .id(id)
        .group("slider")
        .relative()
        .h(px(h))
        .w(px(w))
        .overflow_hidden()
        .rounded(px(R_TILE))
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
                .rounded(px(R_TILE))
                .bg(tk::slider_fill(active))
                .group_hover("slider", |d| d.bg(tk::slider_fill(true)))
                .child(
                    div()
                        .absolute()
                        .right(px(8.))
                        .top(px(h * 0.28))
                        .bottom(px(h * 0.28))
                        .w(px(3.))
                        .rounded_full()
                        .bg(tk::alpha(tk::WHITE, if over_label { 0.25 } else { 1.0 })),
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
                .child(div().min_w_0().truncate().text_size(px(tk::T14)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::text_soft())).child(label))
                .child(div().flex_none().text_size(px(tk::T14)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tk::text())).font_features(tnum()).child(value.into())),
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

/// A thin progress bar: `f` of the way, 0 to 1.
pub fn bar(f: f32) -> Div {
    div()
        .h(px(6.))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(tk::line_strong()))
        .child(div().h_full().w(gpui_kit::relative(f.clamp(0.0, 1.0))).rounded_full().bg(rgb(tk::accent())))
}

/// `bar` for work that comes in steps (files of a batch, pages): it moves from one to the next.
#[derive(IntoElement)]
pub struct StepBar(ElementId, f32);

pub fn step_bar(id: impl Into<ElementId>, f: f32) -> StepBar {
    StepBar(id.into(), f)
}

impl RenderOnce for StepBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        bar(motion::stepped(self.0, self.1, window, cx))
    }
}

// ---------- page furniture ----------

/// A page's header: where you are (small, over the title) on the left, actions on the right.
pub fn page_header(left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .h(px(tk::HEADER_H))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(S4))
        .px(px(tk::PAGE_X))
        .border_b_1()
        .border_color(hairline())
        .child(div().flex_1().min_w_0().flex().items_center().gap(px(S3)).child(left))
        .child(div().flex().flex_none().items_center().gap(px(S3)).child(right))
}

/// The two lines in a page header: a small soft one over the title.
pub fn page_title(over: impl Into<SharedString>, title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(div().text_size(px(tk::T12)).line_height(px(17.)).text_color(rgb(tk::text_soft())).truncate().child(over.into()))
        .child(div().text_size(px(tk::T16)).line_height(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tk::text())).truncate().child(title.into()))
}

/// The brown band at the top of a page.
pub fn hero() -> Div {
    div().relative().overflow_hidden().flex_none().mx(px(tk::PAGE_X)).mt(px(S7)).rounded(px(R_PANEL)).bg(rgb(tk::hero())).flex().items_center().gap(px(S8))
}

/// The line over a hero headline.
pub fn hero_eyebrow(text: impl Into<SharedString>) -> Div {
    div().text_size(px(tk::T15)).text_color(rgb(tk::hero_text())).child(text.into())
}

/// Hero tile size.
pub const TILE_W: f32 = 150.0;
pub const TILE_H: f32 = 196.0;

/// A numbered choice on the hero band: white, or orange when it's the current one, with a
/// line drawing at the bottom. `title` is one or two lines.
pub fn tile(id: impl Into<ElementId>, n: usize, title: impl Into<SharedString>, drawing: crate::art::Drawing, selected: bool) -> Stateful<Div> {
    let title: SharedString = title.into();
    let (fill, num) = if selected { (tk::accent(), tk::on_accent()) } else { (tk::WHITE, tk::accent_deep()) };
    focusable(
        div()
            .id(id)
            .w(px(TILE_W))
            .h(px(TILE_H))
            .flex_none()
            .rounded(px(R_TILE))
            .bg(rgb(fill))
            .text_color(rgb(tk::INK))
            .p(px(S3 + 2.0))
            .flex()
            .flex_col()
            .cursor_pointer()
            .when(!selected, |d| d.hover(|d| d.bg(rgb(tk::PAPER_PRESSED)))),
    )
    .child(div().text_size(px(tk::T12)).line_height(px(17.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(num)).child(format!("{n:02}")))
    .child(
        div()
            .mt(px(S1))
            .font_family(tk::display())
            .text_size(px(tk::T17))
            .line_height(px(20.))
            .font_weight(FontWeight::MEDIUM)
            .children(title.lines().map(|l| div().truncate().child(l.to_string())).collect::<Vec<_>>()),
    )
    .child(div().mt_auto().child(img(crate::art::image(drawing, selected)).w(px(crate::art::W)).h(px(crate::art::H))))
}

/// The row of tiles at the right of the hero, `w` wide (`tiles_w`). It runs to the hero's edge and
/// scrolls sideways when there are more tiles than that. On a page that scrolls under the hero,
/// add `restrict_scroll_to_axis`, so an up-and-down scroll over the tiles still moves the page.
pub fn tiles(id: &'static str, w: f32, items: impl IntoIterator<Item = impl IntoElement>) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(w))
        .flex_none()
        .flex()
        .gap(px(S4))
        // What scrolls is clipped to its box: room for the focus ring.
        .py(px(S1))
        .pl(px(S1))
        .ml(px(-S1))
        .overflow_x_scroll()
        // A sideways swipe is the row's alone; the page under it stays put.
        .on_scroll(|ev, window, cx| {
            let d = ev.delta.pixel_delta(window.line_height());
            if d.x.abs() > d.y.abs() {
                cx.stop_propagation();
            }
        })
        .children(items)
        .child(div().w(px(HERO_PAD - S4)).flex_none())
}

/// Width of a row of `n` tiles: all of them, or with the last one running off the hero's edge.
pub fn tiles_w(n: usize, bleed: bool) -> f32 {
    let row = n as f32 * TILE_W + n.saturating_sub(1) as f32 * S4;
    S1 + if bleed { row - TILE_BLEED } else { row + HERO_PAD }
}

/// On a hero with only text beside its three tiles: the last one runs off the edge, until the
/// page (without the sidebar) has room to spare. A narrow one has the smaller headline instead.
pub fn tiles_bleed(page: f32) -> bool {
    (980.0..1300.0).contains(&page)
}

/// An icon in a ring: orange when what it stands for is on, gray when off.
pub fn ring_icon(icon: Icon, on: bool) -> Div {
    let c = if on { tk::accent() } else { tk::PAPER_SOFT };
    div()
        .size(px(38.))
        .flex_none()
        .rounded_full()
        .border(px(1.5))
        .border_color(rgb(c))
        .flex()
        .items_center()
        .justify_center()
        .child(icon.size(px(tk::ICON_SM)).text_color(rgb(if on { tk::accent() } else { tk::text_soft() })))
}

/// A setting on one line: its icon, name, what it's set to, and its control.
pub fn setting_row(icon: Icon, on: bool, name: impl Into<SharedString>, detail: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div().min_h(px(ROW_H)).flex().items_center().gap(px(S4)).child(div().flex_1().min_w_0().flex().items_center().gap(px(S4)).child(ring_icon(icon, on)).children(row_text(name, detail))).child(div().flex_none().child(control))
}

/// `setting_row` whose icon and text open more settings.
pub fn setting_link(
    id: impl Into<ElementId>,
    icon: Icon,
    on: bool,
    name: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    control: impl IntoElement,
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let main = focusable(div().id(id).flex_1().min_w_0().flex().items_center().gap(px(S4)).rounded_full().cursor_pointer().hover(|d| d.opacity(0.85)))
        .child(ring_icon(icon, on))
        .children(row_text(name, detail))
        .on_click(on_open);
    div().min_h(px(ROW_H)).flex().items_center().gap(px(S4)).child(main).child(div().flex_none().child(control))
}

/// Height of a setting row, with the space under it.
pub const ROW_H: f32 = 58.0;

fn row_text(name: impl Into<SharedString>, detail: impl Into<SharedString>) -> [Div; 2] {
    [
        div().w(px(150.)).flex_none().text_size(px(tk::T14)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tk::text())).child(name.into()),
        div().flex_1().min_w_0().text_size(px(tk::T13)).text_color(rgb(tk::text_soft())).truncate().child(detail.into()),
    ]
}

/// How a hero band with a picture on its left fits its width: the picture's size, the width of
/// its row of three tiles (the rest of them scroll), and the headline's size.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct HeroFit {
    pub picture: (f32, f32),
    pub tiles_w: f32,
    pub headline: f32,
}

/// Fits a picture of `aspect` (width over height), at least `text_w` of text and three tiles
/// into a `w` × `h` hero. The tiles show less of their row when the picture would get small.
pub fn hero_fit(w: f32, h: f32, aspect: f32, text_w: f32) -> HeroFit {
    // A short hero gives the picture half its margins.
    let full = (h - if h < 340.0 { HERO_PAD } else { 2.0 * HERO_PAD }).max(120.0);
    let mut best = None;
    for (tiles, bleed) in [(3, false), (3, true), (2, true)] {
        let right = tiles_w(tiles, bleed);
        let free = w - HERO_PAD - S7 - text_w - S7 - right;
        let cw = (full * aspect).min(free);
        // The last tile runs off the edge before the headline gives up its size.
        if !bleed && text_w + free - cw < tk::T44 * 8.2 {
            continue;
        }
        if cw >= full * aspect * 0.62 || tiles == 2 {
            let cw = cw.max(80.0);
            best = Some((cw, right, text_w + (free - cw).max(0.0)));
            break;
        }
    }
    let (cw, tiles_w, text) = best.expect("the last option always fits");
    let headline = [tk::T44, tk::T36, tk::T32].into_iter().find(|s| s * 8.2 <= text).unwrap_or(tk::T25);
    HeroFit { picture: (cw.floor(), (cw / aspect).floor()), tiles_w, headline }
}

/// Space around the hero's content.
pub const HERO_PAD: f32 = S8;
/// How much of the last tile is cut off when the row runs off the hero's edge.
const TILE_BLEED: f32 = 60.0;

/// The column of cards at a page's right: its title, a link or button across from it, and the
/// cards, which scroll on their own.
pub fn aside(id: &'static str, title: impl IntoElement, link: Option<impl IntoElement>, body: impl IntoElement) -> Div {
    use gpui_kit::component::scroll::ScrollableElement;
    div()
        .w(px(tk::ASIDE_W))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .border_l_1()
        .border_color(hairline())
        .child(div().flex_none().px(px(S7)).pt(px(S6)).pb(px(S2 + 2.0)).flex().items_center().justify_between().gap(px(S2)).child(title).children(link))
        .child(div().flex_1().min_h_0().child(div().id(id).size_full().overflow_y_scrollbar().child(div().flex().flex_col().px(px(S7)).pb(px(S6)).child(body))))
}

/// A quiet text link ("Style", "See all").
pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    focusable(div().id(id).px(px(S1)).rounded(px(6.)).cursor_pointer().text_size(px(tk::T13)).text_color(rgb(tk::text_soft())).hover(|d| d.text_color(rgb(tk::text())))).child(label.into())
}

/// The page below the hero: the main section, and the column of cards on its right.
pub fn split_page(main: impl IntoElement, aside: impl IntoElement) -> Div {
    div().flex_1().min_h_0().flex().mt(px(S7)).border_t_1().border_color(hairline()).child(main).child(aside)
}

// ---------- input ----------

/// The look of a text field shell (inputs, search): page color, 12 px radius, an edge.
#[allow(dead_code)] // part of the shared set; not every window uses it
pub fn input_shell() -> Div {
    div().h(px(tk::CONTROL_H + 4.0)).px(px(S3)).flex().items_center().gap(px(S2)).rounded(px(R_CONTROL)).bg(rgb(tk::void())).border_1().border_color(hairline_strong())
}

// ---------- floating surfaces ----------

/// A card: the card gray, 14 px radius, no edge, no shadow.
pub fn card() -> Div {
    div().rounded(px(R_TILE)).bg(rgb(tk::card())).text_color(rgb(tk::text()))
}

/// A card with a title, a tag at its right, and a line of detail. `current` gives it the
/// orange edge.
pub fn info_card(title: impl Into<SharedString>, tag: Option<Div>, detail: impl Into<SharedString>, current: bool) -> Div {
    card()
        .p(px(S4 - 2.0))
        .border_2()
        .border_color(if current { rgb(tk::accent()).into() } else { tk::ink(0.0) })
        .flex()
        .flex_col()
        .gap(px(S1 + 2.0))
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(S2))
                .child(div().min_w_0().pt(px(2.)).text_size(px(tk::T14)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).child(title.into()))
                .children(tag),
        )
        .child(div().text_size(px(tk::T13)).line_height(px(19.)).text_color(rgb(tk::text_soft())).child(detail.into()))
}

/// A floating surface over other content: 20 px radius, an edge and the soft shadow.
pub fn popover() -> Div {
    div().rounded(px(R_PANEL)).bg(rgb(tk::surface())).border_1().border_color(rgb(tk::pressed())).shadow(float_shadow()).text_color(rgb(tk::text()))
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
            .h(px(tk::BUTTON_M - 2.0))
            .px(px(S3))
            .flex()
            .items_center()
            .gap(px(S3))
            .rounded(px(R_CONTROL))
            .cursor_pointer()
            .text_size(px(tk::T14))
            .text_color(rgb(tk::text()))
            .hover(|d| d.bg(rgb(tk::pressed()))),
    )
    .children(icon.map(|i| i.size(px(tk::ICON)).text_color(rgb(tk::text_soft()))))
    .child(label.into())
}

/// A destructive menu row (Delete): red label and icon, a red wash on hover.
pub fn danger_menu_item(id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>) -> Stateful<Div> {
    focusable(
        div()
            .id(id)
            .h(px(tk::BUTTON_M - 2.0))
            .px(px(S3))
            .flex()
            .items_center()
            .gap(px(S3))
            .rounded(px(R_CONTROL))
            .cursor_pointer()
            .text_size(px(tk::T14))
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
        .border_color(hairline_strong())
        .text_size(px(tk::T12))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(tk::text()))
        .child(text.into())
}

/// A shortcut row: what it does, and the keys.
pub fn shortcut(what: &'static str, keys: impl Into<SharedString>) -> Div {
    div().flex().items_center().justify_between().gap(px(S4)).child(div().text_size(px(tk::T13)).text_color(rgb(tk::text())).child(what)).child(kbd(keys))
}

/// A short notice pill (toasts): pill radius, the soft shadow.
pub fn toast_pill() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(S3))
        .pl(px(S4))
        .pr(px(S2))
        .h(px(tk::TOAST_H))
        .rounded_full()
        .bg(rgb(tk::surface()))
        .border_1()
        .border_color(rgb(tk::pressed()))
        .shadow(float_shadow())
        .text_size(px(tk::T13))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(tk::text()))
}

/// A toast anchored to the bottom centre of its parent. `lasts` is how long its owner keeps it
/// (see `motion::toast`).
pub fn toast_layer(id: impl Into<ElementId>, pill: Div, lasts: Option<std::time::Duration>) -> Div {
    div().absolute().bottom(px(S6)).left_0().right_0().flex().justify_center().child(motion::toast(id, pill, lasts))
}

/// A modal dialog over a scrim: title, a sentence, and its actions (confirm last).
pub fn dialog(title: impl Into<SharedString>, body: impl Into<SharedString>, actions: Vec<Button>, on_dismiss: OnClick) -> Div {
    let card = popover()
        .w(px(400.))
        .p(px(S6))
        .flex()
        .flex_col()
        .gap(px(S3))
        .child(heading(title))
        .child(div().text_size(px(tk::T13)).line_height(px(20.)).text_color(rgb(tk::text_soft())).child(body.into()))
        .child(div().pt(px(S3)).flex().justify_end().gap(px(S2)).children(actions));
    modal("dialog", 0.6, card, on_dismiss)
}

/// `card` in the middle of the page, over a dim that comes in with it.
pub fn modal(id: &'static str, dim: f32, card: Div, on_dismiss: OnClick) -> Div {
    // Modal: the dim takes every click, hover and scroll, so nothing behind it reacts.
    let dim = div().id((id, 0usize)).size_full().occlude().bg(tk::scrim(dim)).on_click(move |e, w, cx| on_dismiss(e, w, cx));
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(div().absolute().inset_0().child(motion::enter((id, 1usize), motion::DIM, dim)))
        .child(motion::enter((id, 2usize), motion::LIFT, card.occlude()))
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

/// A color or gradient swatch: 12 px radius; selected gets a 2 px light outline with a 2 px
/// gap, concentric with the swatch. `fill` is the swatch's own content (a color, or an image
/// rounded to `SWATCH_FILL_R`).
pub fn swatch(id: impl Into<ElementId>, selected: bool, fill: impl IntoElement) -> Stateful<Div> {
    focusable(
        div()
            .id(id)
            .p(px(2.))
            .rounded(px(R_CONTROL + 4.0))
            .border_2()
            .border_color(if selected { Hsla::from(rgb(tk::text())) } else { tk::ink(0.0) })
            .cursor_pointer()
            .hover(|d| d.border_color(if selected { rgb(tk::text()).into() } else { hairline_strong() })),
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
    fn a_hero_fits_its_picture_text_and_tiles() {
        // The design's size: a 9:16 picture at full height and a third tile off the edge.
        let f = hero_fit(1143.0, 420.0, 9.0 / 16.0, 330.0);
        assert_eq!((f.picture, f.tiles_w, f.headline), ((200.0, 356.0), tiles_w(3, true), tk::T44));
        // Nothing overlaps, from the smallest window up, in both shapes.
        for w in [960.0, 1000.0, 1143.0, 1400.0, 2000.0] {
            for h in [240.0, 300.0, 420.0, 600.0] {
                for aspect in [9.0 / 16.0, 16.0 / 9.0] {
                    let f = hero_fit(w, h, aspect, 300.0);
                    assert!(f.picture.0 + f.tiles_w + 300.0 <= w, "{w}x{h} {aspect}: {f:?}");
                    // A tile and part of the next one always show, so the row reads as scrollable.
                    assert!(f.tiles_w > TILE_W + S4 + 40.0, "{w}x{h} {aspect}: {f:?}");
                    assert!(f.picture.1 <= h && f.picture.1 > 60.0, "{w}x{h} {aspect}: {f:?}");
                }
            }
        }
    }
}
