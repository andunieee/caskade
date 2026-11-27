use std::rc::Rc;

use freya::{icons::lucide, prelude::*};
use freya_hypereffect::{
    ButtonProps, ButtonVariant, CardProps, CheckboxProps, InputProps, ProgressProps, SharedSkin,
    Skin,
};

use crate::{
    motion::use_press,
    ui::{ACCENT, NEGATIVE, icon, palette},
};

/// The look of a COP page: the wallet's surfaces, buttons as wide as their label, the wallet's
/// accent for the main action.
pub struct CaskadeSkin;

impl CaskadeSkin {
    pub fn shared() -> SharedSkin {
        Rc::new(CaskadeSkin)
    }
}

impl Skin for CaskadeSkin {
    fn button(&self, props: ButtonProps) -> Element {
        SkinButton {
            label: props.label,
            variant: props.variant,
            enabled: props.enabled,
            on_press: props.on_press,
        }
        .into_element()
    }

    fn card(&self, props: CardProps) -> Element {
        let colors = palette();
        let style = props.style;
        rect()
            .width(Size::fill())
            .padding(16.)
            .spacing(style.space_medium)
            .corner_radius(16.)
            .background(colors.surface_secondary)
            // Titled like the wallet's own sections.
            .map(props.title, |el, title| {
                el.child(
                    label()
                        .font_size(13.)
                        .font_weight(FontWeight::BOLD)
                        .color(colors.text_secondary)
                        .text(title.to_uppercase()),
                )
            })
            .children(props.children)
            .into_element()
    }

    fn input(&self, props: InputProps) -> Element {
        let on_submit = props.on_submit;
        // Sunk into the surface with a frame, in the theme's `input` colors: a filled input is
        // painted in the accent, like the main button.
        rect()
            .width(Size::fill())
            // The view puts the field's label only 2px above it.
            .padding((4., 0., 0., 0.))
            .child(
                Input::new(WritableSetter::new(props.value, props.on_change))
                    .placeholder(props.placeholder)
                    .multiline(props.multiline)
                    .enabled(props.enabled)
                    .on_submit(move |text: String| on_submit.call(text))
                    .theme_layout(
                        InputLayoutThemePartial::new()
                            .corner_radius(CornerRadius::new_all(12.))
                            .padding(Gaps::new(11., 14., 11., 14.)),
                    )
                    .width(Size::fill()),
            )
            .into_element()
    }

    fn checkbox(&self, props: CheckboxProps) -> Element {
        let colors = palette();
        let on_toggle = props.on_toggle;
        rect()
            .horizontal()
            .spacing(10.)
            .cross_align(Alignment::center())
            .maybe(props.enabled, |el| {
                el.cursor(CursorIcon::Pointer)
                    .on_press(move |_| on_toggle.call(()))
            })
            .child(
                rect()
                    .width(Size::px(22.))
                    .height(Size::px(22.))
                    .corner_radius(7.)
                    .center()
                    .background(if props.checked {
                        ACCENT
                    } else {
                        colors.surface_tertiary
                    })
                    .maybe(props.checked, |el| {
                        el.child(icon(lucide::check(), 14., colors.text_inverse))
                    }),
            )
            .maybe(!props.label.is_empty(), |el| {
                el.child(
                    label()
                        .font_size(15.)
                        .color(colors.text_primary)
                        .text(props.label),
                )
            })
            .into_element()
    }

    fn progress(&self, props: ProgressProps) -> Element {
        let colors = palette();
        let bar: Element = match props.fraction {
            Some(fraction) => rect()
                .horizontal()
                .width(Size::fill())
                .height(Size::px(6.))
                .corner_radius(3.)
                .background(colors.surface_tertiary)
                .child(
                    rect()
                        .width(Size::percent(fraction.clamp(0., 1.) * 100.))
                        .height(Size::fill())
                        .corner_radius(3.)
                        .background(ACCENT),
                )
                .into_element(),
            // Not known how far along: a spinner.
            None => CircularLoader::new().size(28.).into_element(),
        };
        rect()
            .width(Size::fill())
            .spacing(6.)
            .map(props.label, |el, text| {
                el.child(
                    label()
                        .font_size(13.)
                        .color(colors.text_secondary)
                        .text(text),
                )
            })
            .child(bar)
            .into_element()
    }
}

#[derive(PartialEq)]
struct SkinButton {
    label: String,
    variant: ButtonVariant,
    enabled: bool,
    on_press: EventHandler<()>,
}

impl Component for SkinButton {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let mut hovering = use_state(|| false);
        let press = use_press();
        let (background, hover, text) = match self.variant {
            ButtonVariant::Primary => (ACCENT, ACCENT.with_a(215), colors.text_inverse),
            ButtonVariant::Danger => (NEGATIVE, NEGATIVE.with_a(215), colors.text_inverse),
            ButtonVariant::Secondary => (
                colors.surface_primary,
                Color::lerp(colors.surface_primary, colors.text_primary, 0.08),
                colors.text_primary,
            ),
            ButtonVariant::Plain => (Color::TRANSPARENT, colors.surface_secondary, ACCENT),
        };
        let on_press = self.on_press.clone();
        // As wide as its label, alone in a column or next to others in a row: one stretched across
        // the page reads as a bar more than as a button. Short labels (`+`) still make a button
        // a finger can hit, but no wider: rows of them have to fit next to the rest.
        rect()
            .maybe(self.enabled, |el| press.apply(el))
            .min_width(Size::px(44.))
            .padding((12., 16.))
            .corner_radius(12.)
            .center()
            .background(if hovering() && self.enabled {
                hover
            } else {
                background
            })
            .opacity(if self.enabled { 1. } else { 0.45 })
            .cursor(if self.enabled {
                CursorIcon::Pointer
            } else {
                CursorIcon::NotAllowed
            })
            .on_pointer_enter(move |_| hovering.set(true))
            .on_pointer_leave(move |_| hovering.set(false))
            .maybe(self.enabled, |el| el.on_press(move |_| on_press.call(())))
            .child(
                label()
                    .font_size(15.)
                    .font_weight(FontWeight::BOLD)
                    .color(text)
                    .text(self.label.clone()),
            )
    }
}
