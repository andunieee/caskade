use freya::{icons::lucide, prelude::*, router::RouterContext};
use freya_cop::CopUri;

use crate::{
    app::Route,
    ark::TxKind,
    cassis::{
        CassisInfo, entry_id,
        store::{Direction, Order, PaymentStatus},
    },
    format::*,
    icons::server_icon,
    screens::{FlowRequest, use_pending_order},
    state::{Network, Unit},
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
        let unit = settings.read().unit;
        let esplora = Network::CURRENT.default_esplora();
        let pending_order = use_pending_order();
        // A pending Cassis payment is named by its payment hash until an Ark transaction carries
        // it; keep following the payment when its id changes.
        let tx = wallet
            .snapshot()
            .and_then(|s| {
                s.history.into_iter().find(|t| {
                    t.txid == self.txid
                        || t.cassis
                            .as_ref()
                            .is_some_and(|c| entry_id(&c.payment_hash) == self.txid)
                })
            })
            // The invoice was just made: show it before the history refresh brings it in.
            .or_else(|| {
                let hash = self.txid.strip_prefix("cassis:")?;
                wallet.cassis()?.payment_entry(hash)
            });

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
        // A pre-confirmed Ark payment is already spendable, so it is not shown as pending.
        let pre_confirmed = tx.pending && tx.kind == TxKind::Ark;
        let pending = (tx.pending && !pre_confirmed)
            || tx
                .cassis
                .as_ref()
                .is_some_and(|c| !c.refund && c.status == PaymentStatus::Pending);
        let failed = tx
            .cassis
            .as_ref()
            .is_some_and(|c| !c.refund && c.status == PaymentStatus::Failed);
        let (title, explanation) = match tx.kind {
            TxKind::Ark if incoming => ("Received", None),
            TxKind::Ark => ("Sent", None),
            TxKind::Boarding => (
                "Deposit",
                Some(
                    "Bitcoin sent onchain to the deposit address. It moves into Arkade when it joins a batch.",
                ),
            ),
            TxKind::Settlement => (
                "Settlement",
                Some(
                    "Coins renewed or settled in an Arkade batch. The id is the batch's onchain commitment transaction.",
                ),
            ),
            TxKind::Offboard => (
                "Onchain withdrawal",
                Some(
                    "Coins sent onchain through an Arkade batch. The id is the batch's commitment transaction.",
                ),
            ),
        };
        let (title, explanation) = match &tx.cassis {
            Some(c) if c.refund => (
                "Cassis refund",
                Some("A Cassis payment that did not go through, taken back once its HTLC expired."),
            ),
            Some(c)
                if c.direction == Direction::Received
                    && c.status == PaymentStatus::Pending
                    && c.txid.is_none() =>
            {
                ("Payment request", None)
            }
            Some(c) if c.direction == Direction::Received => ("Received with Cassis", None),
            Some(_) => ("Sent with Cassis", None),
            None => (title, explanation),
        };
        // A Cassis payment that never locked coins has no Ark transaction.
        let has_txid = !tx.txid.starts_with("cassis:");
        let status = match (&tx.cassis, tx.kind, tx.pending) {
            (Some(c), _, _) if !c.refund && c.likely_failed => "Pending, likely failed",
            (Some(c), _, _) if !c.refund && c.status == PaymentStatus::Pending => {
                if c.direction == Direction::Received {
                    "Waiting for the payment"
                } else {
                    "Waiting for the payee"
                }
            }
            (Some(c), _, _) if !c.refund && c.status == PaymentStatus::Failed => "Failed",
            (_, TxKind::Ark, true) => "Pre-confirmed",
            (_, TxKind::Ark, false) => "Settled",
            (_, _, true) => "Waiting for an onchain confirmation",
            (_, _, false) => "Confirmed",
        };
        let amount_color = if pending || failed {
            colors.text_secondary
        } else if incoming {
            POSITIVE
        } else {
            colors.text_primary
        };
        // What state the payment is in, large enough to see before the amount.
        let hero = match tx.cassis.as_ref().filter(|c| !c.refund) {
            Some(c) if failed => {
                let detail = if c.htlc_pending {
                    match c.refund_at {
                        Some(at) => format!(
                            "The payee did not claim it. The coins can be taken back {}.",
                            format_time(at as i64)
                        ),
                        None => "The payee did not claim it. The coins can be taken back once the HTLC expires.".to_string(),
                    }
                } else if c.direction == Direction::Received {
                    "The invoice expired before it was paid.".to_string()
                } else if let Some(error) = c.error.as_ref().filter(|e| e.as_str() != "expired") {
                    error.clone()
                } else {
                    "The payment did not go through.".to_string()
                };
                Some(status_hero(
                    lucide::circle_alert(),
                    NEGATIVE,
                    if c.direction == Direction::Received {
                        "Payment not received"
                    } else {
                        "Payment failed"
                    },
                    Some(detail),
                ))
            }
            Some(c) if c.likely_failed => {
                let refund = match c.refund_at {
                    Some(at) => format!(
                        "The payee can still claim the locked coins, or they can be taken back {}.",
                        format_time(at as i64)
                    ),
                    None => "The payee can still claim the locked coins, or they can be taken back once the HTLC expires.".to_string(),
                };
                let detail = match &c.error {
                    Some(error) => format!("{error}\n{refund}"),
                    None => refund,
                };
                Some(status_hero(
                    lucide::circle_alert(),
                    ACCENT,
                    "Payment likely failed",
                    Some(detail),
                ))
            }
            Some(c) if c.status == PaymentStatus::Pending => {
                let detail = match c.direction {
                    Direction::Received if c.expires_at > 0 => format!(
                        "This invoice has not been paid yet. It expires {}.",
                        format_time(c.expires_at as i64)
                    ),
                    Direction::Received => "This invoice has not been paid yet.".to_string(),
                    Direction::Sent if c.htlc_pending => {
                        "The coins are locked until the payee claims them.".to_string()
                    }
                    Direction::Sent => "The payment is on its way.".to_string(),
                };
                Some(status_hero(lucide::clock(), ACCENT, status, Some(detail)))
            }
            _ if pre_confirmed => Some(status_hero(
                lucide::circle_check(),
                POSITIVE,
                "Ready to spend",
                Some(
                    "It settles into an Arkade batch when your wallet renews its coins, well before they expire. Nothing to do in the meantime."
                        .to_string(),
                ),
            )),
            _ if pending => Some(status_hero(
                lucide::clock(),
                ACCENT,
                "Pending",
                Some("Waiting for an onchain confirmation.".to_string()),
            )),
            _ => None,
        };
        let explorer = tx
            .kind
            .onchain()
            .then(|| explorer_tx_url(esplora, &tx.txid))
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
                    .maybe_child(hero)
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
                                    .color(amount_color)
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
                                        "Arkade transaction id"
                                    },
                                    &tx.txid,
                                ))
                            }),
                    ))
                    .child(MemoEditor {
                        txid: tx.txid.clone(),
                    })
                    .maybe_child(tx.cassis.as_ref().map(|c| cassis_details(c, unit)))
                    .maybe_child(tx.cassis.as_ref().and_then(|c| htlc_details(c, &tx.txid)))
                    .maybe_child(
                        tx.cassis
                            .as_ref()
                            .filter(|c| !c.route.is_empty())
                            .map(|c| section("Route", route_rows(c, unit))),
                    )
                    .maybe_child(
                        tx.cassis
                            .as_ref()
                            .and_then(|c| c.cop_session.as_deref())
                            .and_then(|session| wallet.cassis()?.order(session))
                            .map(|order| order_details(order, pending_order)),
                    )
                    .maybe_child(explanation.map(|explanation| {
                        paragraph()
                            .width(Size::fill())
                            .font_size(13.)
                            .color(colors.text_secondary)
                            .span(explanation)
                    }))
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

/// The rows of a section, with dividers between them.
fn rows(rows: Vec<Rect>) -> Rect {
    let mut content = rect().width(Size::fill());
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 {
            content = content.child(divider());
        }
        content = content.child(row);
    }
    content
}

/// A row naming another transaction of the history, which opens it.
fn tx_row(title: &'static str, txid: &str) -> Rect {
    let colors = palette();
    let target = txid.to_string();
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .cross_align(Alignment::center())
        .spacing(10.)
        .padding((10., 0.))
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| {
            let _ = RouterContext::get().push(Route::Transaction {
                txid: target.clone(),
            });
        })
        .child(
            label()
                .width(Size::flex(1.))
                .color(colors.text_secondary)
                .text(title),
        )
        .child(label().font_size(13.).text(shorten(txid, 8, 8)))
        .child(icon(lucide::chevron_right(), 16., colors.text_secondary))
}

fn cassis_details(c: &CassisInfo, unit: Unit) -> Rect {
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
        rows.push(kv_row("Description", description.clone()));
    }
    if let Some(note) = &c.payer_note {
        // A note can be long: it wraps under its title.
        rows.push(
            rect()
                .width(Size::fill())
                .spacing(4.)
                .padding((10., 0.))
                .child(label().color(palette().text_secondary).text("Payer's note"))
                .child(SelectableText::new().width(Size::fill()).span(note.clone())),
        );
    }
    rows.push(kv_row("Amount", format_amount(c.amount_sat as i64, unit)));
    if c.fee_sat > 0 {
        rows.push(kv_row("Routing fee", format_amount(c.fee_sat as i64, unit)));
    }
    if c.status == PaymentStatus::Pending && c.txid.is_none() && !c.refund {
        rows.push(kv_row("Expires", format_time(c.expires_at as i64)));
    }
    if let Some(error) = &c.error {
        rows.push(kv_row("Error", error.clone()));
    }
    rows.push(copyable_row("Payment hash", &c.payment_hash));
    section("Cassis payment", self::rows(rows))
}

/// The Ark transactions of the payment's HTLC: the lockup and its refund for a sent payment,
/// the claim for a received one. The one shown is not linked to itself.
fn htlc_details(c: &CassisInfo, shown: &str) -> Option<Rect> {
    let mut list = Vec::new();
    let linked = |title, txid: &String| {
        if txid == shown {
            kv_row(title, shorten(txid, 8, 8))
        } else {
            tx_row(title, txid)
        }
    };
    match c.direction {
        Direction::Sent => {
            if let Some(txid) = &c.txid {
                list.push(linked("Locked in", txid));
            }
            if c.htlc_pending {
                list.push(kv_row(
                    "State",
                    if c.status == PaymentStatus::Failed {
                        "Locked, to be taken back"
                    } else if c.likely_failed {
                        "Locked, likely failed, the payee can still claim it"
                    } else {
                        "Locked, waiting for the payee to claim it"
                    },
                ));
                if let Some(at) = c.refund_at {
                    list.push(kv_row("Refund opens", format_time(at as i64)));
                }
            } else if c.status == PaymentStatus::Done && c.txid.is_some() {
                list.push(kv_row("State", "Claimed by the payee"));
            }
            if let Some(txid) = &c.refund_txid {
                list.push(linked("Taken back in", txid));
            }
        }
        Direction::Received => {
            if let Some(txid) = &c.txid {
                list.push(linked("Claimed in", txid));
            }
        }
    }
    (!list.is_empty()).then(|| section("HTLC", rows(list)))
}

/// The hops a sent payment was routed over, what each charged, and the one it failed at.
pub fn route_rows(c: &CassisInfo, unit: Unit) -> Rect {
    let colors = palette();
    let list = c
        .route
        .iter()
        .zip(c.hop_fees_msat())
        .enumerate()
        .map(|(i, (hop, fee_msat))| {
            let failed = c.failed_hop == u32::try_from(i).ok();
            let (outcome, color) = if failed {
                ("Failed".to_string(), NEGATIVE)
            } else {
                (format_msat(fee_msat, unit), colors.text_primary)
            };
            rect()
                .width(Size::fill())
                .padding((10., 0.))
                .spacing(2.)
                .child(
                    rect()
                        .horizontal()
                        .width(Size::fill())
                        .content(Content::flex())
                        .spacing(12.)
                        .cross_align(Alignment::center())
                        .child(
                            label()
                                .width(Size::flex(1.))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .text(hop.router_name()),
                        )
                        .child(label().max_lines(1).color(color).text(outcome)),
                )
                .child(
                    label()
                        .font_size(12.)
                        .color(colors.text_secondary)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(format!(
                            "{} → {}",
                            network_name(&hop.from),
                            network_name(&hop.to)
                        )),
                )
        })
        .chain(c.hop_error.clone().map(|e| kv_row("Hop error", e)))
        .collect();
    rows(list)
}

/// The order flow the payment was made in, to reopen it.
fn order_details(order: Order, mut pending_order: State<Option<FlowRequest>>) -> Rect {
    let colors = palette();
    let uri = CopUri::parse(&order.uri).ok();
    let title = order
        .name
        .clone()
        .or_else(|| uri.as_ref().map(|u| shorten(&u.endpoint, 8, 8)))
        .unwrap_or_else(|| shorten(&order.uri, 12, 8));
    let head = rect()
        .horizontal()
        .width(Size::fill())
        .padding((10., 0.))
        .spacing(12.)
        .cross_align(Alignment::center())
        .child(server_icon(order.icon.as_deref(), 40.))
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(2.)
                .child(
                    label()
                        .font_weight(FontWeight::BOLD)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(title),
                )
                .maybe_child(order.description.clone().map(|description| {
                    label()
                        .font_size(12.)
                        .color(colors.text_secondary)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(description)
                })),
        );
    rect()
        .width(Size::fill())
        .spacing(8.)
        .child(section(
            "Order",
            rect()
                .width(Size::fill())
                .child(head)
                .child(divider())
                .child(rows(vec![
                    kv_row("Last opened", format_relative(order.last_opened as i64)),
                    copyable_row("Address", &order.uri),
                ])),
        ))
        .maybe_child(uri.map(|uri| {
            let session = order.session.clone();
            Button::new()
                .cursor(CursorIcon::Pointer)
                .expanded()
                .width(Size::fill())
                .outline()
                .on_press(move |_| {
                    pending_order.set(Some(FlowRequest {
                        uri: uri.clone(),
                        session: Some(session.clone()),
                    }));
                    let _ = RouterContext::get().push(Route::Order);
                })
                .child("Reopen the order")
        }))
}

/// The user's own note on a transaction.
#[derive(PartialEq)]
struct MemoEditor {
    txid: String,
}

impl Component for MemoEditor {
    fn render(&self) -> impl IntoElement {
        let mut memos = use_memos();
        let mut editing = use_state(|| false);
        let mut text = use_state(String::new);
        let colors = palette();
        let memo = memos.read().get(&self.txid).cloned();

        if memo.is_none() && !editing() {
            return rect()
                .width(Size::fill())
                .cross_align(Alignment::center())
                .child(text_button("Add a note", ACCENT, move || {
                    text.set(String::new());
                    editing.set(true);
                }))
                .into_element();
        }

        let content = if editing() {
            let save = {
                let txid = self.txid.clone();
                move || {
                    let typed = text.read().trim().to_string();
                    if typed.is_empty() {
                        memos.write().remove(&txid);
                    } else {
                        memos.write().insert(txid.clone(), typed);
                    }
                    editing.set(false);
                }
            };
            let mut save_on_press = save.clone();
            let mut save = save;
            rect()
                .width(Size::fill())
                .padding((10., 0.))
                .spacing(10.)
                .child(
                    Input::new(text)
                        .width(Size::fill())
                        .placeholder("Add a note…")
                        .on_submit(move |_| save()),
                )
                .child(
                    rect()
                        .horizontal()
                        .width(Size::fill())
                        .content(Content::flex())
                        .spacing(8.)
                        .child(
                            Button::new()
                                .cursor(CursorIcon::Pointer)
                                .expanded()
                                .width(Size::flex(1.))
                                .flat()
                                .on_press(move |_| editing.set(false))
                                .child("Cancel"),
                        )
                        .child(
                            Button::new()
                                .cursor(CursorIcon::Pointer)
                                .expanded()
                                .width(Size::flex(1.))
                                .filled()
                                .on_press(move |_| save_on_press())
                                .child("Save"),
                        ),
                )
        } else {
            let current = memo.clone().unwrap_or_default();
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .padding((10., 0.))
                .spacing(12.)
                .cross_align(Alignment::center())
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| {
                    text.set(current.clone());
                    editing.set(true);
                })
                .child(
                    paragraph()
                        .width(Size::flex(1.))
                        .span(memo.unwrap_or_default()),
                )
                .child(icon(lucide::pencil(), 18., colors.text_secondary))
        };
        section("Note", content).into_element()
    }
}
