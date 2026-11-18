use freya::{
    clipboard::Clipboard,
    icons::lucide,
    prelude::*,
};
use qrcode::{
    QrCode,
    render::svg,
};

use crate::{
    format::shorten,
    ui::*,
    wallet::use_wallet,
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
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
        let mut kind = use_state(|| Kind::Ark);
        let snapshot = wallet.snapshot();
        let colors = palette();

        let (address, hint) = match (kind(), &snapshot) {
            (_, None) => (None, "Waiting for the wallet to connect…"),
            (Kind::Ark, Some(s)) => (
                Some(s.ark_address.clone()),
                "Share this address to receive offchain payments from any Ark wallet.",
            ),
            (Kind::Deposit, Some(s)) => (
                Some(s.boarding_address.clone()),
                "Bitcoin sent here is on-chain. Once confirmed, settle it from the Internals tab to move it into Ark.",
            ),
        };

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
                                    .selected(kind() == Kind::Ark)
                                    .on_press(move |_| kind.set(Kind::Ark))
                                    .child("Ark"),
                            )
                            .child(
                                ButtonSegment::new()
                                    .selected(kind() == Kind::Deposit)
                                    .on_press(move |_| kind.set(Kind::Deposit))
                                    .child("On-chain deposit"),
                            ),
                    )
                    .map(address, |el, address| el.child(AddressView { address }))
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
                    .on_press(move |_| {
                        let _ = Clipboard::set(address.clone());
                        let _ = Clipboard::set_primary(address.clone());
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
