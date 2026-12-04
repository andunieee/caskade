use freya::{icons::lucide, prelude::*};
use qrcode::{QrCode, render::svg};

use crate::{
    cassis::{Amount, LinkTerms},
    format::{format_amount, format_fiat_value, parse_amount, parse_fiat},
    icons::server_icon,
    state::{Currency, Unit},
    ui::*,
    wallet::use_wallet,
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A `cop://` link to the wallet's payment portal, which hands each payer a Cassis invoice.
    Cassis,
    Ark,
}

fn qr_svg(data: &str) -> Option<Bytes> {
    let code = QrCode::new(data.as_bytes()).ok()?;
    let image = code
        .render::<svg::Color>()
        .quiet_zone(true)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build();
    Some(Bytes::from(image))
}

#[derive(PartialEq)]
pub struct ReceiveScreen;

impl Component for ReceiveScreen {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let settings = use_settings();
        let fiat = use_fiat();
        let (unit, identity) = {
            let s = settings.read();
            (s.unit, s.identity.clone())
        };
        let currency = fiat.currency;
        let mut kind = use_state(|| Kind::Cassis);
        let amount_text = use_state(String::new);
        let memo = use_state(String::new);
        let mut in_fiat = use_state(|| false);
        let mut with_identity = use_state(|| false);
        let mut with_note = use_state(|| false);
        // Unset until switched: it then follows what the link asks for.
        let mut reuse = use_state(|| None::<bool>);
        let snapshot = wallet.snapshot();
        let colors = palette();

        let typed = amount_text.read().trim().to_string();
        // Below the operator's dust limit no HTLC could be locked for the invoice, so it could
        // never be paid. The pay screen works to the same floor.
        let minimum = snapshot.as_ref().map_or(0, |s| s.server.dust_sat);
        let below_minimum = || {
            Some(format!(
                "Minimum is {}",
                format_amount(minimum as i64, unit)
            ))
        };
        let (amount, amount_error) = if in_fiat() {
            match parse_fiat(&typed, currency) {
                Some(value) if value > 0. => {
                    let sats = fiat
                        .price
                        .map(|price| (value / price * 100_000_000.).round() as u64);
                    if sats.is_some_and(|sats| sats < minimum) {
                        (None, below_minimum())
                    } else {
                        (Some(Amount::Fiat(value, currency)), None)
                    }
                }
                Some(_) => (None, None),
                None if currency == Currency::Jpy => {
                    (None, Some("Enter a whole number of yen".to_string()))
                }
                None => (None, Some("Enter an amount, up to 2 decimals".to_string())),
            }
        } else {
            match parse_amount(&typed, unit) {
                Some(sats) if sats > 0 && sats < minimum => (None, below_minimum()),
                Some(sats) => ((sats > 0).then_some(Amount::Sats(sats)), None),
                None => (
                    None,
                    Some(
                        match unit {
                            Unit::Sats => "Enter a whole number of sats",
                            Unit::Btc => "Enter an amount in BTC, up to 8 decimals",
                        }
                        .to_string(),
                    ),
                ),
            }
        };
        let payer_chooses = amount.is_none() && amount_error.is_none();
        let has_identity = !identity.is_empty();
        // A link that shows who is paid and lets the payer choose suits being printed and shared.
        let reusable = reuse().unwrap_or(payer_chooses && has_identity);
        let terms = LinkTerms {
            amount,
            // With no amount in fiat, the payer types theirs in the currency.
            currency: (payer_chooses && in_fiat()).then_some(currency),
            description: Some(memo.read().trim().to_string()).filter(|m| !m.is_empty()),
            identity: payer_chooses && has_identity && with_identity(),
            note: payer_chooses && with_note(),
            reuse: reusable,
        };

        let amount_status = match (amount_error.as_deref(), amount) {
            (Some(error), _) => Some(error.to_string()),
            (None, None) if in_fiat() => Some(format!(
                "Payer enters {currency}, converted at payment time"
            )),
            (None, None) => None,
            (None, Some(Amount::Sats(sats))) => Some(format!(
                "{} {}",
                format_amount(sats as i64, unit),
                fiat.approx(sats as i64)
            )),
            (None, Some(Amount::Fiat(value, _))) => match fiat.price {
                Some(price) => Some(format!(
                    "≈ {} (converted when paid)",
                    format_amount((value / price * 100_000_000.).round() as i64, unit),
                )),
                None => Some("Waiting for the exchange rate…".to_string()),
            },
        };

        let (address, hint) = match (kind(), &snapshot) {
            (_, None) => (None, "Waiting for the wallet to connect…"),
            (Kind::Ark, Some(s)) => (
                Some(s.ark_address.clone()),
                "Share this address to receive offchain payments from any Arkade wallet. A bare address carries no amount.",
            ),
            (Kind::Cassis, Some(_)) => (None, "Scan with any Cassis wallet."),
        };
        let on_cassis = kind() == Kind::Cassis;

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Request", false))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(16.)
                    .cross_align(Alignment::center())
                    .child(
                        SegmentedButton::new()
                            .child(
                                ButtonSegment::new()
                                    .cursor(CursorIcon::Pointer)
                                    .selected(kind() == Kind::Cassis)
                                    .on_press(move |_| kind.set(Kind::Cassis))
                                    .child("Cassis"),
                            )
                            .child(
                                ButtonSegment::new()
                                    .cursor(CursorIcon::Pointer)
                                    .selected(kind() == Kind::Ark)
                                    .on_press(move |_| kind.set(Kind::Ark))
                                    .child("Arkade"),
                            ),
                    )
                    .map(address, |el, address| el.child(AddressView { address }))
                    .maybe_child((on_cassis && snapshot.is_some()).then(|| CassisLink {
                        terms: terms.clone(),
                        valid: amount_error.is_none(),
                    }))
                    .maybe_child(on_cassis.then(|| {
                        rect()
                            .width(Size::fill())
                            .spacing(6.)
                            .child(
                                rect()
                                    .horizontal()
                                    .width(Size::fill())
                                    .content(Content::flex())
                                    .cross_align(Alignment::center())
                                    .spacing(8.)
                                    .child(
                                        label()
                                            .width(Size::flex(1.))
                                            .font_size(13.)
                                            .color(colors.text_secondary)
                                            .text("Specific amount (optional)"),
                                    )
                                    .child(
                                        SegmentedButton::new()
                                            .child(
                                                ButtonSegment::new()
                                                    .cursor(CursorIcon::Pointer)
                                                    .selected(!in_fiat())
                                                    .on_press(move |_| in_fiat.set(false))
                                                    .child(match unit {
                                                        Unit::Sats => "sat",
                                                        Unit::Btc => "BTC",
                                                    }),
                                            )
                                            .child(
                                                ButtonSegment::new()
                                                    .cursor(CursorIcon::Pointer)
                                                    .selected(in_fiat())
                                                    .on_press(move |_| in_fiat.set(true))
                                                    .child(currency.to_string()),
                                            ),
                                    ),
                            )
                            .child(
                                Input::new(amount_text).width(Size::fill()).placeholder(
                                    match (in_fiat(), unit) {
                                        (true, _) if currency == Currency::Jpy => "e.g. 1500",
                                        (true, _) => "e.g. 12.50",
                                        (false, Unit::Sats) => "e.g. 25000",
                                        (false, Unit::Btc) => "e.g. 0.00025",
                                    },
                                ),
                            )
                            .maybe_child(amount_status.map(|status| {
                                paragraph()
                                    .width(Size::fill())
                                    .font_size(12.)
                                    .color(if amount_error.is_some() {
                                        NEGATIVE
                                    } else {
                                        colors.text_secondary
                                    })
                                    .span(status)
                            }))
                    }))
                    .maybe_child(on_cassis.then(|| {
                        Input::new(memo)
                            .width(Size::fill())
                            .placeholder("What it is for (optional)")
                    }))
                    .maybe_child(on_cassis.then(|| {
                        rect()
                            .width(Size::fill())
                            .background(colors.surface_secondary)
                            .corner_radius(16.)
                            .padding((4., 14.))
                            .maybe_child(payer_chooses.then(|| {
                                option_row(
                                    "Include identity",
                                    if has_identity {
                                        "Show the payer your name and picture"
                                    } else {
                                        "Set up a name or picture in Settings first"
                                    },
                                    Switch::new(WritableSetter::new(
                                        has_identity && with_identity(),
                                        move |on| with_identity.set(on),
                                    ))
                                    .enabled(has_identity)
                                    .cursor(CursorIcon::Pointer),
                                )
                            }))
                            .maybe_child((payer_chooses && has_identity && with_identity()).then(
                                || identity_sample(identity.name.clone(), identity.picture.clone()),
                            ))
                            .maybe_child(payer_chooses.then(divider))
                            .maybe_child(payer_chooses.then(|| {
                                option_row(
                                    "Let the payer leave a note",
                                    "Saved in your payment history",
                                    Switch::new(WritableSetter::new(with_note(), move |on| {
                                        with_note.set(on)
                                    }))
                                    .cursor(CursorIcon::Pointer),
                                )
                            }))
                            .maybe_child(payer_chooses.then(divider))
                            .child(option_row(
                                "Allow reuse",
                                "Can be paid multiple times and saved by payers",
                                Switch::new(WritableSetter::new(reusable, move |on| {
                                    reuse.set(Some(on))
                                }))
                                .cursor(CursorIcon::Pointer),
                            ))
                    }))
                    .child(
                        paragraph()
                            .width(Size::fill())
                            .font_size(13.)
                            .color(colors.text_secondary)
                            .text_align(TextAlign::Center)
                            .span(hint),
                    ),
            )
    }
}

/// A switch, with what it does.
fn option_row(title: &'static str, subtitle: &'static str, switch: Switch) -> Rect {
    let colors = palette();
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .cross_align(Alignment::center())
        .spacing(12.)
        .padding((12., 0.))
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(2.)
                .child(label().text(title))
                .child(
                    paragraph()
                        .width(Size::fill())
                        .font_size(12.)
                        .color(colors.text_secondary)
                        .span(subtitle),
                ),
        )
        .child(switch)
}

/// What the payer will see of the identity.
fn identity_sample(name: Option<String>, picture: Option<String>) -> Rect {
    let colors = palette();
    rect()
        .horizontal()
        .width(Size::fill())
        .cross_align(Alignment::center())
        .spacing(10.)
        .padding((0., 0., 12., 0.))
        .child(server_icon(picture.as_deref(), 36.))
        .child(
            rect()
                .spacing(2.)
                .child(
                    label()
                        .font_size(11.)
                        .color(colors.text_secondary)
                        .text("The payer sees"),
                )
                .child(
                    label()
                        .font_weight(FontWeight::BOLD)
                        .text(name.unwrap_or_else(|| "No name".to_string())),
                ),
        )
}

/// A link to the payment portal for `terms`, made again whenever they change.
#[derive(PartialEq)]
struct CassisLink {
    terms: LinkTerms,
    valid: bool,
}

impl Component for CassisLink {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let unit = use_settings().read().unit;
        let colors = palette();
        let mut link = use_state(|| None::<String>);
        let mut error = use_state(|| None::<String>);
        // Counts the links made: only the latest is shown.
        let mut made = use_state(|| 0u64);
        let on_cassis = wallet.cassis().is_some();

        let wanted = (self.terms.clone(), self.valid, on_cassis);
        use_side_effect_with_deps(&wanted, move |(terms, valid, _)| {
            let (terms, valid) = (terms.clone(), *valid);
            let this = *made.peek() + 1;
            made.set(this);
            link.set(None);
            let Some(cassis) = wallet.peek_cassis().filter(|_| valid) else {
                return;
            };
            spawn(async move {
                let made_link = cassis.receive_link(terms).await;
                if *made.peek() != this {
                    return;
                }
                match made_link {
                    Ok(made_link) => {
                        error.set(None);
                        link.set(Some(made_link));
                    }
                    Err(e) => error.set(Some(e)),
                }
            });
        });

        if !on_cassis {
            return rect()
                .width(Size::fill())
                .child(banner(
                    "This wallet is not on Cassis yet, see Settings.",
                    NEGATIVE,
                ))
                .into_element();
        }
        if let Some(e) = error.read().clone() {
            return rect()
                .width(Size::fill())
                .child(banner(e, NEGATIVE))
                .into_element();
        }

        rect()
            .width(Size::fill())
            .spacing(16.)
            .cross_align(Alignment::center())
            .maybe_child(self.terms.amount.map(|amount| {
                label()
                    .font_size(24.)
                    .font_weight(FontWeight::BOLD)
                    .text(match amount {
                        Amount::Sats(sats) => format_amount(sats as i64, unit),
                        Amount::Fiat(value, currency) => format_fiat_value(value, currency),
                    })
            }))
            .maybe_child(self.terms.currency.map(|currency| {
                label()
                    .font_size(24.)
                    .font_weight(FontWeight::BOLD)
                    .text(format!("Any amount in {currency}"))
            }))
            .child(match link.read().clone() {
                Some(address) => AddressView { address }.into_element(),
                None => rect()
                    .width(Size::px(288.))
                    .height(Size::px(288.))
                    .corner_radius(24.)
                    .background(colors.surface_secondary)
                    .center()
                    .child(CircularLoader::new().size(28.))
                    .into_element(),
            })
            .into_element()
    }
}

#[derive(PartialEq)]
struct AddressView {
    address: String,
}

impl Component for AddressView {
    fn render(&self) -> impl IntoElement {
        let mut copied = use_state(|| false);
        let colors = palette();
        let address = self.address.clone();
        let qr = use_memo({
            let address = self.address.clone();
            move || qr_svg(&address)
        });

        rect()
            .width(Size::fill())
            .spacing(16.)
            .cross_align(Alignment::center())
            .child(
                rect()
                    .padding(14.)
                    .corner_radius(24.)
                    .background(Color::WHITE)
                    .map(qr.read().clone(), |el, bytes| {
                        el.child(
                            SvgViewer::new((self.address.clone(), bytes))
                                .width(Size::px(260.))
                                .height(Size::px(260.)),
                        )
                    }),
            )
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .cross_align(Alignment::center())
                    .spacing(10.)
                    .padding((12., 14.))
                    .corner_radius(14.)
                    .background(colors.surface_secondary)
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| {
                        copy(&address);
                        copied.set(true);
                    })
                    .child(
                        paragraph()
                            .width(Size::flex(1.))
                            .font_size(13.)
                            .font_family("monospace")
                            .span(self.address.clone()),
                    )
                    .child(icon(
                        if copied() {
                            lucide::check()
                        } else {
                            lucide::copy()
                        },
                        18.,
                        if copied() { POSITIVE } else { ACCENT },
                    )),
            )
    }
}
