use freya::prelude::*;

use crate::{
    ark::{
        BoardingOutput,
        Snapshot,
        Vtxo,
        VtxoStatus,
    },
    format::*,
    state::Unit,
    ui::*,
    wallet::use_wallet,
};

#[derive(Clone, PartialEq)]
enum Outcome {
    Working,
    Done(String),
    Failed(String),
}

#[derive(PartialEq)]
pub struct InternalsScreen;

impl Component for InternalsScreen {
    fn render(&self) -> impl IntoElement {
        let settings = use_settings();
        let wallet = use_wallet();
        let (unit, network, ark_server) = {
            let s = settings.read();
            (s.unit, s.network, s.ark_server.clone())
        };
        let mut selected = use_state(Vec::<String>::new);
        let mut outcome = use_state(|| None::<Outcome>);
        let colors = palette();

        // Runs a settlement, then refreshes so the lists reflect the new batch.
        let mut run = move |action: Action| {
            let Some(backend) = wallet.backend() else {
                return;
            };
            outcome.set(Some(Outcome::Working));
            spawn(async move {
                let result = match action {
                    Action::Selected(outpoints) => backend.settle_vtxos(outpoints).await,
                    Action::Everything => backend.settle_all().await,
                    Action::Boarding => backend.settle().await,
                };
                match result {
                    Ok(Some(txid)) => {
                        selected.set(Vec::new());
                        outcome.set(Some(Outcome::Done(format!(
                            "Settled in batch {}",
                            shorten(&txid, 8, 8)
                        ))));
                    }
                    Ok(None) => outcome.set(Some(Outcome::Done("Nothing to settle".to_string()))),
                    Err(error) => outcome.set(Some(Outcome::Failed(error))),
                }
                wallet.refresh().await;
            });
        };

        let Some(snapshot) = wallet.snapshot() else {
            return ScrollView::new()
                .width(Size::fill())
                .height(Size::fill())
                .child(page_header("Internals", false))
                .child(
                    label()
                        .margin((24., 16.))
                        .color(colors.text_secondary)
                        .text("Waiting for the wallet to connect…"),
                )
                .into_element();
        };

        let busy = *outcome.read() == Some(Outcome::Working);
        let Snapshot {
            vtxos,
            boarding,
            server,
            ..
        } = &snapshot;
        let selection = selected.read().clone();

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Internals", false))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(20.)
                    .child(section(
                        "Server",
                        rect()
                            .width(Size::fill())
                            .child(kv_row("Network", network.to_string()))
                            .child(divider())
                            .child(kv_row("Ark server", ark_server))
                            .child(divider())
                            .child(kv_row("Server version", server.version.clone()))
                            .child(divider())
                            .child(kv_row("Dust limit", format_amount(server.dust_sat as i64, unit)))
                            .maybe_child(server.vtxo_min_sat.map(|min| {
                                rect()
                                    .width(Size::fill())
                                    .child(divider())
                                    .child(kv_row("Min. VTXO", format_amount(min as i64, unit)))
                            }))
                            .child(divider())
                            .child(kv_row(
                                "Batch session",
                                format!("{} s", server.session_duration_secs),
                            )),
                    ))
                    .child(section(
                        "Balances",
                        rect()
                            .width(Size::fill())
                            .child(kv_row(
                                "Confirmed",
                                format_amount(snapshot.confirmed_sat as i64, unit),
                            ))
                            .child(divider())
                            .child(kv_row(
                                "Pre-confirmed",
                                format_amount(snapshot.pre_confirmed_sat as i64, unit),
                            ))
                            .child(divider())
                            .child(kv_row(
                                "Recoverable",
                                format_amount(snapshot.recoverable_sat as i64, unit),
                            ))
                            .child(divider())
                            .child(kv_row(
                                "Boarding deposits",
                                format_amount(snapshot.boarding_sat as i64, unit),
                            ))
                            .child(divider())
                            .child(kv_row(
                                "On-chain wallet",
                                format_amount(snapshot.onchain_sat as i64, unit),
                            )),
                    ))
                    .child(section(
                        "VTXOs",
                        rect()
                            .width(Size::fill())
                            .child(kv_row(
                                format!("{} spendable outputs", vtxos.len()),
                                format_amount(
                                    vtxos.iter().map(|v| v.amount_sat).sum::<u64>() as i64,
                                    unit,
                                ),
                            ))
                            .children(vtxos.iter().map(|vtxo| {
                                let outpoint = vtxo.outpoint.clone();
                                let chosen = selection.contains(&outpoint);
                                rect()
                                    .key(&vtxo.outpoint)
                                    .width(Size::fill())
                                    .child(divider())
                                    .child(vtxo_row(vtxo, unit, chosen).on_press(move |_| {
                                        let mut list = selected.write();
                                        match list.iter().position(|o| *o == outpoint) {
                                            Some(i) => {
                                                list.remove(i);
                                            }
                                            None => list.push(outpoint.clone()),
                                        }
                                    }))
                            }))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .spacing(8.)
                                    .padding((10., 0., 6., 0.))
                                    .child(
                                        label()
                                            .font_size(12.)
                                            .color(colors.text_secondary)
                                            .text("Tap VTXOs to select them. Settling swaps them for fresh ones with a new expiry."),
                                    )
                                    .child(
                                        Button::new()
                                            .expanded()
                                            .width(Size::fill())
                                            .filled()
                                            .enabled(!busy && !selection.is_empty())
                                            .on_press({
                                                let selection = selection.clone();
                                                move |_| {
                                                    run(Action::Selected(selection.clone()))
                                                }
                                            })
                                            .child(format!("Settle selected ({})", selection.len())),
                                    )
                                    .child(
                                        Button::new()
                                            .expanded()
                                            .width(Size::fill())
                                            .enabled(!busy && !vtxos.is_empty())
                                            .on_press(move |_| {
                                                run(Action::Everything)
                                            })
                                            .child("Renew all"),
                                    ),
                            ),
                    ))
                    .child(section(
                        "Boarding outputs",
                        rect()
                            .width(Size::fill())
                            .child(kv_row(
                                format!("{} unspent deposits", boarding.len()),
                                format_amount(snapshot.boarding_sat as i64, unit),
                            ))
                            .children(boarding.iter().map(|output| {
                                rect()
                                    .key(&output.outpoint)
                                    .width(Size::fill())
                                    .child(divider())
                                    .child(boarding_row(output, unit))
                            }))
                            .child(
                                rect().width(Size::fill()).padding((10., 0., 6., 0.)).child(
                                    Button::new()
                                        .expanded()
                                        .width(Size::fill())
                                        .filled()
                                        .enabled(!busy && !boarding.is_empty())
                                        .on_press(move |_| {
                                            run(Action::Boarding)
                                        })
                                        .child("Settle boarding outputs"),
                                ),
                            ),
                    ))
                    .maybe_child(outcome.read().clone().filter(|o| *o != Outcome::Working).map(|o| {
                        let (text, color) = match o {
                            Outcome::Done(text) => (text, POSITIVE),
                            Outcome::Failed(error) => (format!("Failed: {error}"), NEGATIVE),
                            Outcome::Working => unreachable!(),
                        };
banner(text, color)
                    }))
                    .maybe_child(busy.then(|| {
                        label()
                            .color(colors.text_secondary)
                            .text("Waiting for the next batch, this can take a while…")
                    }))
                    .child(section(
                        "Addresses",
                        rect()
                            .width(Size::fill())
                            .child(address_row("Ark", &snapshot.ark_address))
                            .child(divider())
                            .child(address_row("Boarding", &snapshot.boarding_address))
                            .child(divider())
                            .child(address_row("On-chain wallet", &snapshot.onchain_address)),
                    )),
            )
            .into_element()
    }
}

enum Action {
    /// Only the VTXOs the user ticked.
    Selected(Vec<String>),
    /// Every VTXO and boarding output.
    Everything,
    /// Boarding outputs plus VTXOs that are expiring.
    Boarding,
}

fn vtxo_row(vtxo: &Vtxo, unit: Unit, selected: bool) -> Rect {
    let colors = palette();
    let status = match vtxo.status {
        VtxoStatus::PreConfirmed => pill("Pre-confirmed", ACCENT),
        VtxoStatus::Confirmed => pill("Confirmed", POSITIVE),
        VtxoStatus::Recoverable => pill("Recoverable", colors.info),
    };

    rect()
        .width(Size::fill())
        .padding((10., 6.))
        .spacing(4.)
        .corner_radius(10.)
        .background(if selected {
            ACCENT.with_a(36)
        } else {
            Color::TRANSPARENT
        })
        .child(
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .spacing(6.)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .width(Size::flex(1.))
                        .font_weight(FontWeight::BOLD)
                        .text(format_amount(vtxo.amount_sat as i64, unit)),
                )
                .child(status),
        )
        .child(
            label()
                .font_size(12.)
                .color(colors.text_secondary)
                .text(format!("Expires {}", format_time(vtxo.expires_at))),
        )
        .child(
            label()
                .font_size(12.)
                .font_family("monospace")
                .color(colors.text_secondary)
                .text(shorten(&vtxo.outpoint, 14, 8)),
        )
}

fn boarding_row(output: &BoardingOutput, unit: Unit) -> Rect {
    let colors = palette();
    let confirmations = match output.confirmations {
        0 => pill("Unconfirmed", ACCENT),
        n if n < 6 => pill(format!("{n} conf"), ACCENT),
        n => pill(format!("{n} conf"), POSITIVE),
    };

    rect()
        .width(Size::fill())
        .padding((10., 0.))
        .spacing(4.)
        .child(
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .spacing(6.)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .width(Size::flex(1.))
                        .font_weight(FontWeight::BOLD)
                        .text(format_amount(output.amount_sat as i64, unit)),
                )
                .child(confirmations),
        )
        .child(
            SelectableText::new()
                .font_size(12.)
                .font_family("monospace")
                .color(colors.text_secondary)
                .span(output.outpoint.clone()),
        )
        .child(
            SelectableText::new()
                .width(Size::fill())
                .font_size(12.)
                .font_family("monospace")
                .color(colors.text_secondary)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .span(output.address.clone()),
        )
}

fn address_row(title: &'static str, address: &str) -> Rect {
    let colors = palette();
    rect()
        .width(Size::fill())
        .padding((10., 0.))
        .spacing(4.)
        .child(label().color(colors.text_secondary).text(title))
        .child(
            SelectableText::new()
                .width(Size::fill())
                .font_size(12.)
                .font_family("monospace")
                .span(address.to_string()),
        )
}
