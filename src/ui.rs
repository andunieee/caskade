use freya::{clipboard::Clipboard, icons::lucide, prelude::*, router::RouterContext};

use crate::{
    format::format_fiat,
    motion::{Pop, Pulse, use_press},
    state::{Currency, Settings, Unit},
};

pub const ACCENT: Color = Color::from_rgb(139, 92, 246);
pub const POSITIVE: Color = Color::from_rgb(76, 200, 120);
pub const NEGATIVE: Color = Color::from_rgb(235, 95, 95);

/// The theme colors the app uses, read from the active theme.
#[derive(Clone)]
pub struct ColorsSheet {
    pub surface_primary: Color,
    pub surface_secondary: Color,
    pub surface_tertiary: Color,
    pub border: Color,
    pub info: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_placeholder: Color,
    pub text_inverse: Color,
}

pub fn palette() -> ColorsSheet {
    let theme = get_theme_or_default();
    let theme = theme.read();
    ColorsSheet {
        surface_primary: theme.color(ColorRole::SurfacePrimary),
        surface_secondary: theme.color(ColorRole::SurfaceSecondary),
        surface_tertiary: theme.color(ColorRole::SurfaceTertiary),
        border: theme.color(ColorRole::Border),
        info: theme.color(ColorRole::Info),
        text_primary: theme.color(ColorRole::TextPrimary),
        text_secondary: theme.color(ColorRole::TextSecondary),
        text_placeholder: theme.color(ColorRole::TextPlaceholder),
        text_inverse: theme.color(ColorRole::TextInverse),
    }
}

pub fn use_settings() -> State<Settings> {
    use_consume::<State<Settings>>()
}

/// The user's notes on transactions, by history id.
#[derive(Clone, Copy)]
pub struct Memos(pub State<std::collections::BTreeMap<String, String>>);

pub fn use_memos() -> State<std::collections::BTreeMap<String, String>> {
    use_consume::<Memos>().0
}

pub fn icon(bytes: Bytes, size: f32, color: Color) -> SvgViewer {
    SvgViewer::new(bytes)
        .stroke(color)
        .width(Size::px(size))
        .height(Size::px(size))
}

/// Round icon badge used for list rows and actions.
pub fn icon_badge(bytes: Bytes, size: f32, color: Color, background: Color) -> Rect {
    rect()
        .width(Size::px(size))
        .height(Size::px(size))
        .corner_radius(size / 2.)
        .background(background)
        .center()
        .child(icon(bytes, size * 0.5, color))
}

/// Screen title row, with an optional back button.
pub fn page_header(title: impl Into<String>, back: bool) -> Rect {
    let colors = palette();
    rect()
        .horizontal()
        .width(Size::fill())
        .padding((14., 16., 10., 16.))
        .spacing(8.)
        .cross_align(Alignment::center())
        .maybe(back, |el| {
            el.child(
                rect()
                    .padding(6.)
                    .corner_radius(99.)
                    .background(colors.surface_secondary)
                    .cursor(CursorIcon::Pointer)
                    .on_press(|_| RouterContext::get().go_back())
                    .child(icon(lucide::chevron_left(), 22., colors.text_primary)),
            )
        })
        .child(
            label()
                .font_size(24.)
                .font_weight(FontWeight::BOLD)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .text(title.into()),
        )
}

/// A titled group of content on a rounded surface.
pub fn section(title: &'static str, content: impl Into<Element>) -> Rect {
    let colors = palette();
    rect()
        .width(Size::fill())
        .spacing(8.)
        .child(
            label()
                .font_size(13.)
                .font_weight(FontWeight::BOLD)
                .color(colors.text_secondary)
                .text(title.to_uppercase())
                .margin((0., 4.)),
        )
        .child(
            rect()
                .width(Size::fill())
                .background(colors.surface_secondary)
                .corner_radius(16.)
                .padding((4., 14.))
                .child(content),
        )
}

pub fn kv_row(key: impl Into<String>, value: impl Into<String>) -> Rect {
    let colors = palette();
    let value = value.into();
    rect()
        .horizontal()
        .width(Size::fill())
        .padding((10., 0.))
        .spacing(12.)
        .cross_align(Alignment::center())
        .child(label().color(colors.text_secondary).text(key.into()))
        .child(
            SelectableText::new()
                .width(Size::flex(1.))
                .text_align(TextAlign::End)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .span(value),
        )
}

pub fn divider() -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(1.))
        .background(palette().border)
}

pub fn pill(text: impl Into<String>, color: Color) -> Rect {
    rect()
        .padding((3., 8.))
        .corner_radius(99.)
        .background(color.with_a(40))
        .child(
            label()
                .font_size(11.)
                .font_weight(FontWeight::BOLD)
                .color(color)
                .text(text.into()),
        )
}

/// Pill showing the current connection state of the wallet.
pub fn connection_label(status: &crate::wallet::Status, refreshing: bool) -> (Color, String) {
    use crate::wallet::Status;
    match status {
        Status::Connecting => (ACCENT, "Connecting…".to_string()),
        Status::NoWallet => (ACCENT, "No wallet".to_string()),
        Status::Failed(_) => (NEGATIVE, "Offline".to_string()),
        Status::Ready if refreshing => (ACCENT, "Syncing…".to_string()),
        Status::Ready => (POSITIVE, "Synced".to_string()),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum PadKey {
    Digit(u64),
    DoubleZero,
    Dot,
    Backspace,
}

/// Keypad rows. BTC amounts get a decimal point where sats get `00`.
pub fn keypad(unit: Unit) -> [[PadKey; 3]; 4] {
    let extra = match unit {
        Unit::Sats => PadKey::DoubleZero,
        Unit::Btc => PadKey::Dot,
    };
    [
        [PadKey::Digit(1), PadKey::Digit(2), PadKey::Digit(3)],
        [PadKey::Digit(4), PadKey::Digit(5), PadKey::Digit(6)],
        [PadKey::Digit(7), PadKey::Digit(8), PadKey::Digit(9)],
        [extra, PadKey::Digit(0), PadKey::Backspace],
    ]
}

/// Applies a key press to keypad input in the given unit, refusing input that is not a valid
/// amount or exceeds 21M BTC.
pub fn press_key(text: &str, key: PadKey, unit: Unit) -> String {
    let mut next = text.to_string();
    match key {
        PadKey::Backspace => {
            next.pop();
        }
        PadKey::Dot if !next.contains('.') => {
            if next.is_empty() {
                next.push('0');
            }
            next.push('.');
        }
        PadKey::Dot => {}
        PadKey::DoubleZero if !next.is_empty() => next.push_str("00"),
        PadKey::DoubleZero => {}
        PadKey::Digit(0) if next == "0" => {}
        PadKey::Digit(d) => {
            if next == "0" {
                next.clear();
            }
            next.push_str(&d.to_string());
        }
    }
    match crate::format::parse_amount(&next, unit) {
        // 21M BTC is the most there can ever be.
        Some(sat) if sat <= 21_000_000 * 100_000_000 => next,
        _ => text.to_string(),
    }
}

pub fn keypad_button(key: PadKey, on_press: impl FnMut(PadKey) + 'static) -> Rect {
    rect().width(Size::flex(1.)).child(KeypadButton {
        key,
        on_press: on_press.into(),
    })
}

#[derive(PartialEq)]
struct KeypadButton {
    key: PadKey,
    on_press: EventHandler<PadKey>,
}

impl Component for KeypadButton {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let press = use_press();
        let key = self.key;
        let on_press = self.on_press.clone();
        press
            .apply(rect())
            .width(Size::fill())
            .height(Size::px(52.))
            .center()
            .corner_radius(14.)
            .background(colors.surface_secondary)
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| on_press.call(key))
            .child(keypad_label(key, colors.text_primary))
    }
}

fn keypad_label(key: PadKey, color: Color) -> Element {
    match key {
        PadKey::Digit(d) => label()
            .font_size(22.)
            .font_weight(FontWeight::BOLD)
            .text(d.to_string())
            .into_element(),
        PadKey::DoubleZero => label()
            .font_size(22.)
            .font_weight(FontWeight::BOLD)
            .text("00")
            .into_element(),
        PadKey::Dot => label()
            .font_size(22.)
            .font_weight(FontWeight::BOLD)
            .text(".")
            .into_element(),
        PadKey::Backspace => icon(lucide::delete(), 24., color).into_element(),
    }
}

/// A large, tinted mark at the top of a payment screen: its icon, the state the payment is in,
/// and a line of detail. Pending payments pass [`ACCENT`], failed ones [`NEGATIVE`].
pub fn status_hero(
    bytes: Bytes,
    color: Color,
    title: impl Into<String>,
    detail: Option<String>,
) -> Rect {
    let badge = Pop(icon_badge(bytes, 72., color, color.with_a(40)).into_element());
    rect()
        .width(Size::fill())
        .center()
        .spacing(8.)
        .padding((20., 16.))
        .corner_radius(18.)
        .background(color.with_a(24))
        // A pending payment keeps pulsing until it settles.
        .child(if color == ACCENT {
            Pulse {
                content: badge.into_element(),
                size: 72.,
                reach: 14.,
                color,
            }
            .into_element()
        } else {
            badge.into_element()
        })
        .child(
            label()
                .font_size(22.)
                .font_weight(FontWeight::BOLD)
                .color(color)
                .text(title.into()),
        )
        .maybe_child(detail.as_ref().map(|detail| {
            SelectableText::new()
                .width(Size::fill())
                .text_align(TextAlign::Center)
                .font_size(13.)
                .color(palette().text_secondary)
                .span(detail.clone())
        }))
        // A failure's detail is the error, worth copying into a bug report.
        .maybe_child(
            detail
                .filter(|_| color == NEGATIVE)
                .map(|text| CopyButton { text }),
        )
}

/// A tinted message box for errors and results. Its text can be selected, and errors
/// ([`NEGATIVE`]) get a button to copy them.
pub fn banner(text: impl Into<String>, color: Color) -> Rect {
    let text = text.into();
    banner_frame(color)
        .child(
            SelectableText::new()
                .width(Size::flex(1.))
                .font_size(13.)
                .color(color)
                .span(text.clone()),
        )
        .maybe_child((color == NEGATIVE).then(|| CopyButton { text }))
}

/// A banner that does something when pressed, so its text is plain rather than selectable.
pub fn tappable_banner(
    text: impl Into<String>,
    color: Color,
    mut on_press: impl FnMut() + 'static,
) -> Rect {
    banner_frame(color)
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| on_press())
        .child(
            paragraph()
                .width(Size::flex(1.))
                .font_size(13.)
                .color(color)
                .span(text.into()),
        )
}

fn banner_frame(color: Color) -> Rect {
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .cross_align(Alignment::center())
        .spacing(10.)
        .padding(12.)
        .corner_radius(12.)
        .background(color.with_a(36))
}

/// The fiat currency and its live price, if loaded.
#[derive(Clone, Copy, PartialEq)]
pub struct Fiat {
    pub currency: Currency,
    pub price: Option<f64>,
}

impl Fiat {
    /// `≈ $12.34`, or nothing while no price is known.
    pub fn approx(&self, sat: i64) -> String {
        format_fiat(sat, self.currency, self.price)
            .map(|f| format!("≈ {f}"))
            .unwrap_or_default()
    }

    pub fn text(&self, sat: i64) -> String {
        format_fiat(sat, self.currency, self.price).unwrap_or_default()
    }
}

pub fn use_fiat() -> Fiat {
    let settings = use_settings();
    let wallet = crate::wallet::use_wallet();
    let currency = settings.read().currency;
    let price = wallet.prices.read().get(currency);
    Fiat { currency, price }
}

/// Copies `text` to the clipboard.
pub fn copy(text: &str) {
    Clipboard::set_text_deferred(text.to_string());
}

/// A small button that copies `text` and briefly shows a check mark.
#[derive(PartialEq)]
pub struct CopyButton {
    pub text: String,
}

impl Component for CopyButton {
    fn render(&self) -> impl IntoElement {
        let mut copied = use_state(|| false);
        let colors = palette();
        let press = use_press();
        let text = self.text.clone();
        press
            .apply(rect())
            .padding(8.)
            .corner_radius(99.)
            .background(colors.surface_primary)
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| {
                copy(&text);
                copied.set(true);
            })
            .child(if copied() {
                Pop(icon(lucide::check(), 16., POSITIVE).into_element()).into_element()
            } else {
                icon(lucide::copy(), 16., ACCENT).into_element()
            })
    }
}

/// A labelled monospace value that can be selected and copied.
pub fn copyable_row(title: impl Into<String>, value: &str) -> Rect {
    let colors = palette();
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .cross_align(Alignment::center())
        .spacing(10.)
        .padding((10., 0.))
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(4.)
                .child(label().color(colors.text_secondary).text(title.into()))
                .child(
                    SelectableText::new()
                        .width(Size::fill())
                        .font_size(12.)
                        .font_family("monospace")
                        .span(value.to_string()),
                ),
        )
        .child(CopyButton {
            text: value.to_string(),
        })
}

/// Explorer page of an onchain transaction, derived from the Esplora API URL
/// (`https://mempool.space/api` serves its explorer at `https://mempool.space`).
pub fn explorer_tx_url(esplora: &str, txid: &str) -> Option<String> {
    let base = esplora.trim_end_matches('/').strip_suffix("/api")?;
    Some(format!("{base}/tx/{txid}"))
}

/// A secondary text action, e.g. "Open in explorer".
pub fn text_button(
    text: impl Into<String>,
    color: Color,
    mut on_press: impl FnMut() + 'static,
) -> Rect {
    rect()
        .padding((8., 12.))
        .corner_radius(10.)
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| on_press())
        .child(
            label()
                .font_weight(FontWeight::BOLD)
                .color(color)
                .text(text.into()),
        )
}
