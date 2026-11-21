use freya::{icons::lucide, prelude::*};

use crate::{ark::TxKind, format::*, ui::*, wallet::use_wallet};

#[derive(PartialEq)]
pub struct TransactionScreen {
    pub txid: String,
}

impl Component for TransactionScreen {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let settings = use_settings();
        let fiat = use_fiat();
        let colors = palette();
        let (unit, esplora) = {
            let s = settings.read();
            (s.unit, s.esplora.clone())
        };
        let tx = wallet
            .snapshot()
            .and_then(|s| s.history.into_iter().find(|t| t.txid == self.txid));

        let Some(tx) = tx else {
            return ScrollView::new()
                .width(Size::fill())
                .height(Size::fill())
                .child(page_header("Transaction", true))
                .child(
                    label()
                        .margin((24., 16.))
                        .color(colors.text_secondary)
                        .text("This transaction is not in the wallet history."),
                )
                .into_element();
        };

        let incoming = tx.amount_sat > 0;
        let (title, explanation) = match tx.kind {
            TxKind::Ark if incoming => ("Received", "An offchain payment into this wallet."),
            TxKind::Ark => ("Sent", "An offchain payment out of this wallet."),
            TxKind::Boarding => (
                "Deposit",
                "Bitcoin sent onchain to the deposit address. It moves into Ark when it joins a batch.",
            ),
            TxKind::Settlement => (
                "Settlement",
                "Coins renewed or settled in an Ark batch. The id is the batch's onchain commitment transaction.",
            ),
            TxKind::Offboard => (
                "Onchain withdrawal",
                "Coins sent onchain through an Ark batch. The id is the batch's commitment transaction.",
            ),
        };
        let status = match (tx.kind, tx.pending) {
            (TxKind::Ark, true) => "Pre-confirmed, settles in the next batch",
            (TxKind::Ark, false) => "Settled",
            (_, true) => "Waiting for an onchain confirmation",
            (_, false) => "Confirmed",
        };
        let explorer = tx
            .kind
            .onchain()
            .then(|| explorer_tx_url(&esplora, &tx.txid))
            .flatten();

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Transaction", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(20.)
                    .child(
                        rect()
                            .width(Size::fill())
                            .center()
                            .spacing(6.)
                            .padding((18., 0.))
                            .child(
                                label()
                                    .font_size(34.)
                                    .font_weight(FontWeight::BOLD)
                                    .color(if incoming {
                                        POSITIVE
                                    } else {
                                        colors.text_primary
                                    })
                                    .text(format_signed_amount(tx.amount_sat, unit)),
                            )
                            .child(
                                label()
                                    .color(colors.text_secondary)
                                    .text(fiat.approx(tx.amount_sat.abs())),
                            ),
                    )
                    .child(section(
                        "Details",
                        rect()
                            .width(Size::fill())
                            .child(kv_row("Type", title))
                            .child(divider())
                            .child(kv_row("Status", status))
                            .child(divider())
                            .child(kv_row(
                                "Time",
                                tx.time.map_or("Unconfirmed".to_string(), format_time),
                            ))
                            .child(divider())
                            .child(copyable_row(
                                if tx.kind.onchain() {
                                    "Onchain transaction id"
                                } else {
                                    "Ark transaction id"
                                },
                                &tx.txid,
                            )),
                    ))
                    .child(
                        paragraph()
                            .width(Size::fill())
                            .font_size(13.)
                            .color(colors.text_secondary)
                            .span(explanation),
                    )
                    .maybe_child(explorer.map(|url| {
                        let link = url.clone();
                        rect()
                            .width(Size::fill())
                            .spacing(8.)
                            .child(copyable_row("Explorer", &url))
                            .child(
                                Button::new()
                                    .expanded()
                                    .width(Size::fill())
                                    .on_press(move |_| Platform::get().open_url(link.clone()))
                                    .child(
                                        rect()
                                            .horizontal()
                                            .spacing(8.)
                                            .cross_align(Alignment::center())
                                            .child(icon(lucide::external_link(), 18., ACCENT))
                                            .child("Open in explorer"),
                                    ),
                            )
                    })),
            )
            .into_element()
    }
}
