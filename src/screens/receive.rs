use freya::{icons::lucide, prelude::*};
use qrcode::{QrCode, render::svg};

use crate::{
    cassis::{Amount, LinkTerms, ReceiveLink},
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
        let snapshot = wallet.snapshot();
        let colors = palette();

        let typed = amount_text.read().trim().to_string();
        let (amount, amount_error) = if in_fiat() {
            match parse_fiat(&typed, currency) {
                Some(value) => ((value > 0.).then_some(Amount::Fiat(value, currency)), None),
                None if currency == Currency::Jpy => (None, Some("Enter a whole number of yen")),
                None => (None, Some("Enter an amount, up to 2 decimals")),
            }
        } else {
            match parse_amount(&typed, unit) {
                Some(sats) => ((sats > 0).then_some(Amount::Sats(sats)), None),
                None => (
                    None,
                    Some(match unit {
                        Unit::Sats => "Enter a whole number of sats",
                        Unit::Btc => "Enter an amount in BTC, up to 8 decimals",
                    }),
                ),
            }
        };
        let payer_chooses = amount.is_none() && amount_error.is_none();
        let has_identity = !identity.is_empty();
        let terms = LinkTerms {
            amount,
            description: Some(memo.read().trim().to_string()).filter(|m| !m.is_empty()),
            identity: payer_chooses && has_identity && with_identity(),
            note: payer_chooses && with_note(),
        };

        let amount_status = match (amount_error, amount) {
            (Some(error), _) => error.to_string(),
            (None, None) => "The payer will choose any amount".to_string(),
            (None, Some(Amount::Sats(sats))) => format!(
                "{} {}",
                format_amount(sats as i64, unit),
                fiat.approx(sats as i64)
            ),
            (None, Some(Amount::Fiat(value, currency))) => match fiat.price {
                Some(price) => format!(
                    "1 BTC = {} now, so {} is {}. The rate is taken again when the payer asks for the invoice.",
                    format_fiat_value(price, currency),
                    format_fiat_value(value, currency),
                    format_amount((value / price * 100_000_000.).round() as i64, unit),
                ),
                None => "Waiting for the exchange rate…".to_string(),
            },
        };

        let (address, hint) = match (kind(), &snapshot) {
            (_, None) => (None, "Waiting for the wallet to connect…"),
            (Kind::Ark, Some(s)) => (
                Some(s.ark_address.clone()),
                "Share this address to receive offchain payments from any Ark wallet. A bare address carries no amount.",
            ),
            (Kind::Cassis, Some(_)) => (
                None,
                "Payers scan the link with a Cassis wallet and get an invoice from this app, on any network Cassis routes from. Keep the app open until you are paid: the link is answered from here.",
            ),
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
                                    .child("Ark"),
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
                            .child(
                                paragraph()
                                    .width(Size::fill())
                                    .font_size(12.)
                                    .color(if amount_error.is_some() {
                                        NEGATIVE
                                    } else {
                                        colors.text_secondary
                                    })
                                    .span(amount_status),
                            )
                    }))
                    .maybe_child(on_cassis.then(|| {
                        Input::new(memo)
                            .width(Size::fill())
                            .placeholder("What it is for (optional)")
                    }))
                    .maybe_child((on_cassis && payer_chooses).then(|| {
                        rect()
                            .width(Size::fill())
                            .background(colors.surface_secondary)
                            .corner_radius(16.)
                            .padding((4., 14.))
                            .child(option_row(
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
                            ))
                            .maybe_child((has_identity && with_identity()).then(|| {
                                identity_sample(identity.name.clone(), identity.picture.clone())
                            }))
                            .child(divider())
                            .child(option_row(
                                "Let the payer leave a note",
                                "Kept with the payment, not in the invoice",
                                Switch::new(WritableSetter::new(with_note(), move |on| {
                                    with_note.set(on)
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
        let mut link = use_state(|| None::<ReceiveLink>);
        let mut error = use_state(|| None::<String>);
        let mut received = use_state(|| None::<u64>);
        // Counts the links made: a link that is no longer the latest stops waiting.
        let mut made = use_state(|| 0u64);
        // Bumped for a new link after a payment.
        let mut again = use_state(|| 0u64);
        let cassis = wallet.cassis();
        let on_cassis = cassis.is_some();

        let wanted = (self.terms.clone(), self.valid, on_cassis, again());
        use_side_effect_with_deps(&wanted, move |(terms, valid, _, _)| {
            let (terms, valid) = (terms.clone(), *valid);
            let this = *made.peek() + 1;
            made.set(this);
            link.set(None);
            received.set(None);
            let Some(cassis) = wallet.peek_cassis().filter(|_| valid) else {
                return;
            };
            spawn(async move {
                let made_link = cassis.receive_link(terms).await;
                if *made.peek() != this {
                    return;
                }
                let made_link = match made_link {
                    Ok(made_link) => made_link,
                    Err(e) => return error.set(Some(e)),
                };
                error.set(None);
                link.set(Some(made_link.clone()));
                // Each payer who opens the link gets an invoice of their own: the first one
                // paid is what was received. The store tells when a payment settles.
                let mut changes = cassis.watch_payments();
                loop {
                    if *made.peek() != this {
                        return;
                    }
                    let paid = cassis
                        .link_invoices(&made_link)
                        .into_iter()
                        .find(|invoice| cassis.is_settled(&invoice.payment_hash));
                    if let Some(invoice) = paid {
                        received.set(Some(invoice.amount_sat));
                        wallet.refresh().await;
                        return;
                    }
                    if changes.changed().await.is_err() {
                        return;
                    }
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
        if let Some(received) = received() {
            return rect()
                .width(Size::fill())
                .padding((12., 0.))
                .spacing(14.)
                .cross_align(Alignment::center())
                .child(icon_badge(
                    lucide::check(),
                    72.,
                    POSITIVE,
                    POSITIVE.with_a(40),
                ))
                .child(
                    label()
                        .font_size(22.)
                        .font_weight(FontWeight::BOLD)
                        .text(format!("Received {}", format_amount(received as i64, unit))),
                )
                .child(
                    Button::new()
                        .cursor(CursorIcon::Pointer)
                        .expanded()
                        .width(Size::fill())
                        .filled()
                        .on_press(move |_| *again.write() += 1)
                        .child("New request"),
                )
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
            .child(match link.read().clone() {
                Some(link) => AddressView { address: link.uri }.into_element(),
                None => rect()
                    .width(Size::px(288.))
                    .height(Size::px(288.))
                    .corner_radius(24.)
                    .background(colors.surface_secondary)
                    .center()
                    .child(CircularLoader::new().size(28.))
                    .into_element(),
            })
            .maybe_child(link.read().is_some().then(|| {
                rect()
                    .horizontal()
                    .spacing(8.)
                    .cross_align(Alignment::center())
                    .child(CircularLoader::new().size(18.))
                    .child(
                        label()
                            .font_size(13.)
                            .color(colors.text_secondary)
                            .text("Waiting for a payment"),
                    )
            }))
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
