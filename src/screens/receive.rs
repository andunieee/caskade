use std::time::Duration;

use freya::{icons::lucide, prelude::*};
use qrcode::{QrCode, render::svg};

use crate::{
    ark::{onchain_uri, payment_uri},
    cassis::ReceiveLink,
    format::{format_amount, parse_amount, shorten},
    state::Unit,
    ui::*,
    wallet::use_wallet,
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A BIP21 link with both addresses: Ark wallets pay offchain, others onchain.
    Unified,
    Ark,
    Deposit,
    /// A `cop://` link to the wallet's payment portal, which hands each payer a Cassis invoice.
    Cassis,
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
        let mut kind = use_state(|| Kind::Unified);
        let amount_text = use_state(String::new);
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
            (Kind::Unified, Some(s)) => (
                Some(payment_uri(&s.boarding_address, &s.ark_address, amount_sat)),
                "Works with any wallet: Ark wallets pay instantly offchain, other Bitcoin wallets pay onchain.",
            ),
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
            .child(page_header("Receive", false))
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
                                    .selected(kind() == Kind::Unified)
                                    .on_press(move |_| kind.set(Kind::Unified))
                                    .child("Any wallet"),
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
                            )
                            .child(
                                ButtonSegment::new()
                                    .cursor(CursorIcon::Pointer)
                                    .selected(kind() == Kind::Cassis)
                                    .on_press(move |_| kind.set(Kind::Cassis))
                                    .child("Cassis"),
                            ),
                    )
                    .map(address, |el, address| el.child(AddressView { address }))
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
                    .maybe_child((kind() == Kind::Cassis && snapshot.is_some()).then(|| {
                        CassisLink {
                            amount_sat,
                            valid: amount_error.is_none(),
                        }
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

#[derive(Clone, PartialEq)]
enum Stage {
    Asking,
    /// The link, and the amount it asks for: `None` if the payer chooses it.
    Waiting(ReceiveLink, Option<u64>),
    Done(u64),
    Failed(String),
}

/// A link to the payment portal for the amount typed above, or for what the payer chooses.
#[derive(PartialEq)]
struct CassisLink {
    amount_sat: Option<u64>,
    valid: bool,
}

impl Component for CassisLink {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let unit = use_settings().read().unit;
        let colors = palette();
        let memo = use_state(String::new);
        let mut stage = use_state(|| Stage::Asking);
        let mut busy = use_state(|| false);
        let amount_sat = self.amount_sat;

        let Some(cassis) = wallet.cassis() else {
            return rect()
                .width(Size::fill())
                .child(banner(
                    "This wallet is not on Cassis yet, see Settings.",
                    NEGATIVE,
                ))
                .into_element();
        };

        let create = move |_| {
            if busy() {
                return;
            }
            busy.set(true);
            let cassis = cassis.clone();
            let note = memo.read().trim().to_owned();
            let note = (!note.is_empty()).then_some(note);
            spawn(async move {
                match cassis.receive_link(amount_sat, note).await {
                    Ok(link) => {
                        let request = link.request.clone();
                        stage.set(Stage::Waiting(link, amount_sat));
                        busy.set(false);
                        // Each payer who opens the link gets an invoice of their own: the first
                        // one paid is what was received.
                        loop {
                            async_io::Timer::after(Duration::from_secs(2)).await;
                            if !matches!(*stage.peek(), Stage::Waiting(..)) {
                                return;
                            }
                            let paid = cassis
                                .link_invoices(&request)
                                .into_iter()
                                .find(|invoice| cassis.is_settled(&invoice.payment_hash));
                            if let Some(invoice) = paid {
                                stage.set(Stage::Done(invoice.amount_sat));
                                wallet.refresh().await;
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        stage.set(Stage::Failed(e));
                        busy.set(false);
                    }
                }
            });
        };

        let button = |text: &'static str| {
            Button::new()
                .cursor(CursorIcon::Pointer)
                .expanded()
                .width(Size::fill())
                .child(text)
        };

        match stage.read().clone() {
            Stage::Asking => rect()
                .width(Size::fill())
                .spacing(12.)
                .child(
                    Input::new(memo)
                        .width(Size::fill())
                        .placeholder("What it is for (optional)"),
                )
                .child(
                    button(if busy() {
                        "Making the link…"
                    } else if amount_sat.is_some() {
                        "Create link"
                    } else {
                        "Create link, payer chooses the amount"
                    })
                    .filled()
                    .enabled(self.valid && !busy())
                    .on_press(create),
                )
                .into_element(),
            Stage::Waiting(link, sats) => {
                rect()
                    .width(Size::fill())
                    .spacing(16.)
                    .cross_align(Alignment::center())
                    .child(label().font_size(24.).font_weight(FontWeight::BOLD).text(
                        sats.map_or("Any amount".to_string(), |a| format_amount(a as i64, unit)),
                    ))
                    .child(AddressView { address: link.uri })
                    .child(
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
                            ),
                    )
                    .child(
                        button("New link")
                            .flat()
                            .on_press(move |_| stage.set(Stage::Asking)),
                    )
                    .into_element()
            }
            Stage::Done(received) => rect()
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
                    button("Done")
                        .filled()
                        .on_press(move |_| stage.set(Stage::Asking)),
                )
                .into_element(),
            Stage::Failed(error) => rect()
                .width(Size::fill())
                .spacing(12.)
                .child(banner(error, NEGATIVE))
                .child(
                    button("Try again")
                        .outline()
                        .on_press(move |_| stage.set(Stage::Asking)),
                )
                .into_element(),
        }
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
                        label()
                            .width(Size::flex(1.))
                            .font_size(13.)
                            .max_lines(1)
                            .text(shorten(&self.address, 16, 10)),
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
            .child(
                SelectableText::new()
                    .width(Size::fill())
                    .font_size(12.)
                    .font_family("monospace")
                    .color(colors.text_secondary)
                    .span(self.address.clone()),
            )
    }
}
