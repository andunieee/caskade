use freya::{icons::lucide, prelude::*};
use qrcode::{QrCode, render::svg};

use crate::{
    ark::{onchain_uri, payment_uri},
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
