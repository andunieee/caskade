use freya::{icons::lucide, prelude::*};
use qrcode::{QrCode, render::svg};

use crate::{
    ark::onchain_uri,
    cassis::ReceiveLink,
    format::{format_amount, parse_amount},
    state::Unit,
    ui::*,
    wallet::use_wallet,
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A `cop://` link to the wallet's payment portal, which hands each payer a Cassis invoice.
    Cassis,
    Ark,
    Deposit,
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
        let unit = settings.read().unit;
        let mut kind = use_state(|| Kind::Cassis);
        let amount_text = use_state(String::new);
        let memo = use_state(String::new);
        let snapshot = wallet.snapshot();
        let colors = palette();

        let amount = parse_amount(amount_text.read().trim(), unit);
        let amount_sat = amount.filter(|a| *a > 0);
        let amount_error = amount.is_none().then(|| match unit {
            Unit::Sats => "Enter a whole number of sats",
            Unit::Btc => "Enter an amount in BTC, up to 8 decimals",
        });

        let (address, hint) = match (kind(), &snapshot) {
            (_, None) => (None, "Waiting for the wallet to connect…"),
            (Kind::Ark, Some(s)) => (
                Some(s.ark_address.clone()),
                "Share this address to receive offchain payments from any Ark wallet. A bare address carries no amount.",
            ),
            (Kind::Deposit, Some(s)) => (
                Some(match amount_sat {
                    Some(amount) => onchain_uri(&s.boarding_address, amount),
                    None => s.boarding_address.clone(),
                }),
                "Bitcoin sent here is onchain. Once confirmed it moves into Ark automatically in the next batch, while the app is open.",
            ),
            (Kind::Cassis, Some(_)) => (
                None,
                "Payers scan the link with a Cassis wallet and get an invoice from this app, on any network Cassis routes from. Keep the app open until you are paid: the link is answered from here.",
            ),
        };
        let accepts_amount = kind() != Kind::Ark;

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
                            )
                            .child(
                                ButtonSegment::new()
                                    .cursor(CursorIcon::Pointer)
                                    .selected(kind() == Kind::Deposit)
                                    .on_press(move |_| kind.set(Kind::Deposit))
                                    .child("Onchain"),
                            ),
                    )
                    .map(address, |el, address| el.child(AddressView { address }))
                    .maybe_child((kind() == Kind::Cassis && snapshot.is_some()).then(|| {
                        CassisLink {
                            amount_sat,
                            memo: memo.read().trim().to_string(),
                            valid: amount_error.is_none(),
                        }
                    }))
                    .maybe_child(accepts_amount.then(|| {
                        rect()
                            .width(Size::fill())
                            .spacing(6.)
                            .child(label().font_size(13.).color(colors.text_secondary).text(
                                match unit {
                                    Unit::Sats => "Request an amount (sat, optional)",
                                    Unit::Btc => "Request an amount (BTC, optional)",
                                },
                            ))
                            .child(Input::new(amount_text).width(Size::fill()).placeholder(
                                match unit {
                                    Unit::Sats => "e.g. 25000",
                                    Unit::Btc => "e.g. 0.00025",
                                },
                            ))
                            .child(
                                label()
                                    .font_size(12.)
                                    .color(if amount_error.is_some() {
                                        NEGATIVE
                                    } else {
                                        colors.text_secondary
                                    })
                                    .text(amount_error.map(str::to_string).unwrap_or_else(|| {
                                        amount_sat
                                            .map(|a| {
                                                format!(
                                                    "{} {}",
                                                    format_amount(a as i64, unit),
                                                    fiat.approx(a as i64)
                                                )
                                            })
                                            .unwrap_or_default()
                                    })),
                            )
                    }))
                    .maybe_child((kind() == Kind::Cassis).then(|| {
                        Input::new(memo)
                            .width(Size::fill())
                            .placeholder("What it is for (optional)")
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

/// A link to the payment portal for the amount typed, or for what the payer chooses with none,
/// made again whenever the amount or the note change.
#[derive(PartialEq)]
struct CassisLink {
    amount_sat: Option<u64>,
    memo: String,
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

        let wanted = (
            self.amount_sat,
            self.memo.clone(),
            self.valid,
            on_cassis,
            again(),
        );
        use_side_effect_with_deps(&wanted, move |(amount_sat, memo, valid, _, _)| {
            let (amount_sat, memo, valid) = (*amount_sat, memo.clone(), *valid);
            let this = *made.peek() + 1;
            made.set(this);
            link.set(None);
            received.set(None);
            let Some(cassis) = wallet.peek_cassis().filter(|_| valid) else {
                return;
            };
            spawn(async move {
                let note = (!memo.is_empty()).then_some(memo);
                let made_link = cassis.receive_link(amount_sat, note).await;
                if *made.peek() != this {
                    return;
                }
                let made_link = match made_link {
                    Ok(made_link) => made_link,
                    Err(e) => return error.set(Some(e)),
                };
                error.set(None);
                let request = made_link.request.clone();
                link.set(Some(made_link));
                // Each payer who opens the link gets an invoice of their own: the first one
                // paid is what was received. The store tells when a payment settles.
                let mut changes = cassis.watch_payments();
                loop {
                    if *made.peek() != this {
                        return;
                    }
                    let paid = cassis
                        .link_invoices(&request)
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
            .child(
                label().font_size(24.).font_weight(FontWeight::BOLD).text(
                    self.amount_sat
                        .map_or("Payer chooses the amount".to_string(), |a| {
                            format_amount(a as i64, unit)
                        }),
                ),
            )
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
