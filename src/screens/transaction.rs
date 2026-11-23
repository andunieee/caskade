use freya::{icons::lucide, prelude::*};

use crate::{
    ark::TxKind,
    cassis::{
        CassisInfo,
        store::{Direction, PaymentStatus},
    },
    format::*,
    ui::*,
    wallet::use_wallet,
};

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
        let (title, explanation) = match &tx.cassis {
            Some(c) if c.refund => (
                "Cassis refund",
                "A Cassis payment that did not go through, taken back once its HTLC expired.",
            ),
            Some(c) if c.direction == Direction::Received => (
                "Received with Cassis",
                "A Cassis payment into this wallet, claimed from the HTLC the payer locked to it.",
            ),
            Some(_) => (
                "Sent with Cassis",
                "A Cassis payment: the coins were locked in an HTLC the payee claims by revealing the payment's secret.",
            ),
            None => (title, explanation),
        };
        // A Cassis payment that never locked coins has no Ark transaction.
        let has_txid = !tx.txid.starts_with("cassis:");
        let status = match (&tx.cassis, tx.kind, tx.pending) {
            (Some(c), _, _) if !c.refund && c.status == PaymentStatus::Pending => {
                "Waiting for the payee"
            }
            (Some(c), _, _) if !c.refund && c.status == PaymentStatus::Failed => "Failed",
            (_, TxKind::Ark, true) => "Pre-confirmed, settles in the next batch",
            (_, TxKind::Ark, false) => "Settled",
            (_, _, true) => "Waiting for an onchain confirmation",
            (_, _, false) => "Confirmed",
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
                            .maybe(has_txid, |el| {
                                el.child(divider()).child(copyable_row(
                                    if tx.kind.onchain() {
                                        "Onchain transaction id"
                                    } else {
                                        "Ark transaction id"
                                    },
                                    &tx.txid,
                                ))
                            }),
                    ))
                    .maybe_child(tx.cassis.as_ref().map(|c| cassis_details(c, unit)))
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
                                    .cursor(CursorIcon::Pointer)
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

fn cassis_details(c: &CassisInfo, unit: crate::state::Unit) -> Rect {
    let mut rows = Vec::new();
    if let Some(peer) = &c.peer {
        let key = if c.direction == Direction::Sent {
            "To"
        } else {
            "From"
        };
        rows.push(kv_row(key, peer.clone()));
    }
    if let Some(description) = &c.description {
        rows.push(kv_row("For", description.clone()));
    }
    rows.push(kv_row("Amount", format_amount(c.amount_sat as i64, unit)));
    if c.fee_sat > 0 {
        rows.push(kv_row("Routing fee", format_amount(c.fee_sat as i64, unit)));
    }
    if let Some(error) = &c.error {
        rows.push(kv_row("Error", error.clone()));
    }
    rows.push(copyable_row("Payment hash", &c.payment_hash));

    let mut content = rect().width(Size::fill());
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 {
            content = content.child(divider());
        }
        content = content.child(row);
    }
    section("Cassis payment", content)
}
