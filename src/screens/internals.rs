use freya::prelude::*;

use crate::{
    ark::{
        BoardingOutput, BoardingStatus, ClaimEstimate, ExitOutput, ExitPlan, Snapshot, Vtxo,
        VtxoStatus, parse_onchain_address,
    },
    format::*,
    state::{Network, Unit},
    ui::*,
    wallet::{OpKind, OpState, Wallet, use_wallet},
};

/// Something loaded on demand from the backend.
#[derive(Clone, PartialEq)]
enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

#[derive(PartialEq)]
pub struct InternalsScreen;

impl Component for InternalsScreen {
    fn render(&self) -> impl IntoElement {
        let settings = use_settings();
        let wallet = use_wallet();
        let (unit, ark_server) = {
            let s = settings.read();
            (s.unit, s.ark_server.clone())
        };
        let network = Network::CURRENT;
        let mut selected = use_state(Vec::<String>::new);
        let mut batch_fee = use_state(|| Load::<u64>::Idle);
        let colors = palette();

        // The renewal fee only depends on the coins, so estimate it once per visit.
        use_hook(move || {
            if let Some(backend) = wallet.backend() {
                batch_fee.set(Load::Loading);
                spawn(async move {
                    batch_fee.set(match backend.estimate_batch_fee().await {
                        Ok(fee) => Load::Ready(fee),
                        Err(e) => Load::Failed(e),
                    });
                });
            }
        });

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

        let busy = wallet.busy();
        let Snapshot {
            vtxos,
            boarding,
            server,
            ..
        } = &snapshot;
        let selection = selected.read().clone();
        let settleable: Vec<String> = boarding
            .iter()
            .filter(|b| b.status == BoardingStatus::Settleable)
            .map(|b| b.outpoint.clone())
            .collect();
        let fee_text = match &*batch_fee.read() {
            Load::Ready(fee) => format!(
                "Renewing everything costs about {} in batch fees.",
                format_amount(*fee as i64, unit)
            ),
            Load::Loading => "Estimating batch fees…".to_string(),
            Load::Failed(e) => format!("Could not estimate batch fees: {e}"),
            Load::Idle => String::new(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Internals", false))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(20.)
                    .child(OperationBanner)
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
                            .maybe_child(server.utxo_min_sat.map(|min| {
                                rect()
                                    .width(Size::fill())
                                    .child(divider())
                                    .child(kv_row("Min. onchain output", format_amount(min as i64, unit)))
                            }))
                            .maybe_child(server.boarding_exit_delay.map(|delay| {
                                rect()
                                    .width(Size::fill())
                                    .child(divider())
                                    .child(kv_row("Deposit window", delay.to_string()))
                            }))
                            .maybe_child(server.unilateral_exit_delay.map(|delay| {
                                rect()
                                    .width(Size::fill())
                                    .child(divider())
                                    .child(kv_row("Exit delay", delay.to_string()))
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
                            .child(kv_row("Confirmed", format_amount(snapshot.confirmed_sat as i64, unit)))
                            .child(divider())
                            .child(kv_row("Pre-confirmed", format_amount(snapshot.pre_confirmed_sat as i64, unit)))
                            .child(divider())
                            .child(kv_row("Recoverable", format_amount(snapshot.recoverable_sat as i64, unit)))
                            .child(divider())
                            .child(kv_row("Boarding deposits", format_amount(snapshot.boarding_sat as i64, unit)))
                            .child(divider())
                            .child(kv_row("Claimable onchain", format_amount(snapshot.claimable_sat as i64, unit)))
                            .child(divider())
                            .child(kv_row("Onchain wallet", format_amount(snapshot.onchain_sat as i64, unit))),
                    ))
                    .child(section(
                        "VTXOs",
                        rect()
                            .width(Size::fill())
                            .child(kv_row(
                                format!("{} outputs", vtxos.len()),
                                format_amount(vtxos.iter().map(|v| v.amount_sat).sum::<u64>() as i64, unit),
                            ))
                            .children(vtxos.iter().map(|vtxo| {
                                let outpoint = vtxo.outpoint.clone();
                                let chosen = selection.contains(&outpoint);
                                rect()
                                    .key(&vtxo.outpoint)
                                    .width(Size::fill())
                                    .child(divider())
                                    .child(
                                        vtxo_row(vtxo, unit, chosen)
                                            .cursor(CursorIcon::Pointer)
                                            .on_press(move |_| {
                                                let mut list = selected.write();
                                                match list.iter().position(|o| *o == outpoint) {
                                                    Some(i) => {
                                                        list.remove(i);
                                                    }
                                                    None => list.push(outpoint.clone()),
                                                }
                                            }),
                                    )
                            }))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .spacing(8.)
                                    .padding((10., 0., 6., 0.))
                                    .child(hint("VTXOs renew automatically before they expire while the app is open. Tap VTXOs to renew them now."))
                                    .maybe_child((!fee_text.is_empty()).then(|| hint(fee_text)))
                                    .child(
                                        Button::new()
                                            .cursor(CursorIcon::Pointer)
                                            .expanded()
                                            .width(Size::fill())
                                            .filled()
                                            .enabled(!busy && !selection.is_empty())
                                            .on_press({
                                                let selection = selection.clone();
                                                move |_| {
                                                    let vtxos = selection.clone();
                                                    if wallet
                                                        .run(OpKind::Settle, move |b| async move {
                                                            b.settle_outputs(vtxos, Vec::new()).await
                                                        })
                                                        .is_some()
                                                    {
                                                        selected.set(Vec::new());
                                                    }
                                                }
                                            })
                                            .child(format!("Renew selected ({})", selection.len())),
                                    )
                                    .child(
                                        Button::new()
                                            .cursor(CursorIcon::Pointer)
                                            .expanded()
                                            .width(Size::fill())
                                            .enabled(!busy && !vtxos.is_empty())
                                            .on_press(move |_| {
                                                wallet.run(OpKind::Settle, |b| async move { b.settle_all().await });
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
                                format_amount(boarding.iter().map(|b| b.amount_sat).sum::<u64>() as i64, unit),
                            ))
                            .children(boarding.iter().map(|output| {
                                rect()
                                    .key(&output.outpoint)
                                    .width(Size::fill())
                                    .child(divider())
                                    .child(boarding_row(output, unit))
                            }))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .spacing(8.)
                                    .padding((10., 0., 6., 0.))
                                    .child(hint("Confirmed deposits join the next batch automatically. Deposits that miss their window can only be claimed back onchain, below."))
                                    .child(
                                        Button::new()
                                            .cursor(CursorIcon::Pointer)
                                            .expanded()
                                            .width(Size::fill())
                                            .filled()
                                            .enabled(!busy && !settleable.is_empty())
                                            .on_press(move |_| {
                                                let boarding = settleable.clone();
                                                wallet.run(OpKind::Settle, move |b| async move {
                                                    b.settle_outputs(Vec::new(), boarding).await
                                                });
                                            })
                                            .child("Settle deposits now"),
                                    ),
                            ),
                    ))
                    .child(section("Onchain wallet", OnchainWallet))
                    .child(section("Unilateral exit", UnilateralExit))
                    .child(section("Claim onchain", Claim))
                    .child(section(
                        "Addresses",
                        rect()
                            .width(Size::fill())
                            .child(copyable_row("Ark", &snapshot.ark_address))
                            .child(divider())
                            .child(copyable_row("Boarding", &snapshot.boarding_address))
                            .child(divider())
                            .child(copyable_row("Onchain wallet", &snapshot.onchain_address)),
                    )),
            )
            .into_element()
    }
}

fn hint(text: impl Into<String>) -> Paragraph {
    paragraph()
        .width(Size::fill())
        .font_size(12.)
        .color(palette().text_secondary)
        .span(text.into())
}

/// Shows the current or last wallet operation, wherever it was started.
#[derive(PartialEq)]
struct OperationBanner;

impl Component for OperationBanner {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let operation = wallet.operation();
        rect().width(Size::fill()).maybe_child(operation.map(|op| {
            let id = op.id;
            let (text, color) = match op.state {
                OpState::Running if op.kind.joins_batch() => (
                    format!(
                        "{} Waiting for the next batch can take a while.",
                        op.kind.running_text()
                    ),
                    ACCENT,
                ),
                OpState::Running => (op.kind.running_text().to_string(), ACCENT),
                OpState::Done(Some(txid)) => (
                    format!(
                        "Done, transaction {}. Tap to dismiss.",
                        shorten(&txid, 8, 8)
                    ),
                    POSITIVE,
                ),
                OpState::Done(None) => ("Nothing to do. Tap to dismiss.".to_string(), POSITIVE),
                OpState::Failed(error) => (format!("Failed: {error} Tap to dismiss."), NEGATIVE),
            };
            banner(text, color)
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| wallet.dismiss_operation(id))
        }))
    }
}

#[derive(PartialEq)]
struct OnchainWallet;

impl Component for OnchainWallet {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let unit = use_settings().read().unit;
        let Some(snapshot) = wallet.snapshot() else {
            return rect();
        };
        let busy = wallet.busy();

        rect()
            .width(Size::fill())
            .child(kv_row("Balance", format_amount(snapshot.onchain_sat as i64, unit)))
            .child(divider())
            .child(copyable_row("Address", &snapshot.onchain_address))
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(8.)
                    .padding((10., 0., 6., 0.))
                    .child(hint("A plain onchain wallet from the same recovery phrase. It pays the fees of a unilateral exit and receives the change of onchain claims."))
                    .child(
                        Button::new()
                            .cursor(CursorIcon::Pointer)
                            .expanded()
                            .width(Size::fill())
                            .enabled(!busy && snapshot.onchain_sat > 0)
                            .on_press(move |_| {
                                wallet.run(OpKind::MoveToArk, |b| async move {
                                    b.move_onchain_to_ark().await.map(Some)
                                });
                            })
                            .child("Move everything to Ark"),
                    ),
            )
    }
}

/// Publishing the VTXO tree onchain without the server, the way out if it stops cooperating.
#[derive(PartialEq)]
struct UnilateralExit;

impl Component for UnilateralExit {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let unit = use_settings().read().unit;
        let mut plan = use_state(|| Load::<ExitPlan>::Idle);
        let mut confirming = use_state(|| false);
        let colors = palette();
        let (exit_started, snapshot) = {
            let model = wallet.model.read();
            (model.exit_started, model.snapshot.clone())
        };
        let Some(snapshot) = snapshot else {
            return rect();
        };
        let busy = wallet.busy();
        let exits = snapshot.exits.clone();
        let no_exits = exits.is_empty();

        let mut check = move || {
            let Some(backend) = wallet.backend() else {
                return;
            };
            plan.set(Load::Loading);
            spawn(async move {
                match backend.exit_plan().await {
                    Ok(fresh) => {
                        // Nothing left to publish or claim: the exit is over.
                        if fresh.branches.is_empty()
                            && no_exits
                            && wallet.model.peek_state().exit_started
                        {
                            wallet.set_exit_started(false);
                        }
                        plan.set(Load::Ready(fresh));
                    }
                    Err(e) => plan.set(Load::Failed(e)),
                }
            });
        };
        // Keep an exit in progress up to date without the user asking.
        use_hook(move || {
            if exit_started {
                check();
            }
        });

        // Re-check once a broadcast finished.
        let last_exit_op = wallet
            .operation()
            .filter(|op| op.kind == OpKind::Exit && op.state != OpState::Running)
            .map(|op| op.id);
        use_side_effect_with_deps(&last_exit_op, move |id| {
            if id.is_some() {
                check();
            }
        });

        let continue_exit = move || {
            wallet.set_exit_started(true);
            wallet.run(OpKind::Exit, |b| async move {
                b.continue_exit()
                    .await
                    .map(|n| Some(format!("{n} transactions broadcast")))
            });
        };

        let status = match plan.read().clone() {
            Load::Idle => None,
            Load::Loading => Some(hint("Checking exit transactions…").into_element()),
            Load::Failed(e) => {
                Some(banner(format!("Could not check the exit: {e}"), NEGATIVE).into_element())
            }
            Load::Ready(plan) => Some(exit_status(&plan, &snapshot, unit).into_element()),
        };
        let can_continue = matches!(&*plan.read(), Load::Ready(p) if p.remaining() > 0);
        let started = exit_started || matches!(&*plan.read(), Load::Ready(p) if p.started());

        rect()
            .width(Size::fill())
            .spacing(8.)
            .padding((10., 0., 10., 0.))
            .child(hint(
                "If the Ark server disappears or refuses to cooperate, your VTXOs can be published onchain without it. Each step needs a confirmation, and after the last one the coins are locked for the exit delay before you can claim them. This costs onchain fees, paid by the onchain wallet, and cannot be undone.",
            ))
            .maybe_child(exit_started.then(|| {
                banner("An exit is in progress. Automatic renewal is paused.", ACCENT)
            }))
            .maybe_child(status)
            .children(exits.iter().map(|exit| exit_row(exit, unit)))
            .child(
                Button::new()
                    .cursor(CursorIcon::Pointer)
                    .expanded()
                    .width(Size::fill())
                    .enabled(!matches!(&*plan.read(), Load::Loading))
                    .on_press(move |_| check())
                    .child("Check exit status"),
            )
            .maybe_child((can_continue && !started && !confirming()).then(|| {
                Button::new()
                    .cursor(CursorIcon::Pointer)
                    .expanded()
                    .width(Size::fill())
                    .enabled(!busy)
                    .on_press(move |_| confirming.set(true))
                    .child("Start unilateral exit")
            }))
            .maybe_child((confirming() && !started).then(|| {
                rect()
                    .width(Size::fill())
                    .spacing(8.)
                    .child(banner(
                        "Start the exit? Your Ark balance will move onchain over several blocks and you pay the fees. Only do this if the server is not working.",
                        NEGATIVE,
                    ))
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
                                    .on_press(move |_| confirming.set(false))
                                    .child("Cancel"),
                            )
                            .child(
                                Button::new()
                                    .cursor(CursorIcon::Pointer)
                                    .expanded()
                                    .width(Size::flex(1.))
                                    .filled()
                                    .enabled(!busy)
                                    .on_press(move |_| {
                                        confirming.set(false);
                                        continue_exit();
                                    })
                                    .child("Start exit"),
                            ),
                    )
            }))
            .maybe_child((can_continue && started).then(|| {
                Button::new()
                    .cursor(CursorIcon::Pointer)
                    .expanded()
                    .width(Size::fill())
                    .filled()
                    .enabled(!busy)
                    .on_press(move |_| continue_exit())
                    .child("Broadcast next step")
            }))
            .maybe_child((no_exits && matches!(&*plan.read(), Load::Ready(p) if p.branches.is_empty())).then(|| {
                label()
                    .font_size(13.)
                    .color(colors.text_secondary)
                    .text("No VTXOs to exit.")
            }))
    }
}

fn exit_status(plan: &ExitPlan, snapshot: &Snapshot, unit: Unit) -> Rect {
    let colors = palette();
    let short = plan.fee_estimate_sat > snapshot.onchain_sat;
    rect()
        .width(Size::fill())
        .spacing(4.)
        .children(plan.branches.iter().enumerate().map(|(i, branch)| {
            let state = if branch.confirmed == branch.total {
                "published".to_string()
            } else if branch.in_mempool {
                format!(
                    "{}/{} confirmed, waiting for a block",
                    branch.confirmed, branch.total
                )
            } else {
                format!("{}/{} confirmed", branch.confirmed, branch.total)
            };
            kv_row(format!("VTXO {}", i + 1), state)
        }))
        .maybe_child((plan.remaining() > 0).then(|| {
            kv_row(
                format!("{} transactions left", plan.remaining()),
                format!(
                    "≈ {} in fees",
                    format_amount(plan.fee_estimate_sat as i64, unit)
                ),
            )
        }))
        .maybe_child((short && plan.remaining() > 0).then(|| {
            banner(
                format!(
                    "The onchain wallet has {}. Send at least {} to its address before continuing.",
                    format_amount(snapshot.onchain_sat as i64, unit),
                    format_amount(plan.fee_estimate_sat as i64, unit)
                ),
                NEGATIVE,
            )
        }))
        .maybe_child((plan.branches.is_empty()).then(|| {
            label()
                .font_size(13.)
                .color(colors.text_secondary)
                .text("Every VTXO is published or there are none left.")
        }))
}

fn exit_row(exit: &ExitOutput, unit: Unit) -> Rect {
    let status = match (exit.claimable, exit.claimable_at) {
        (true, _) => pill("Ready to claim", POSITIVE),
        (false, Some(at)) => pill(format!("Claimable {}", format_relative(at)), ACCENT),
        (false, None) => pill("Unconfirmed", ACCENT),
    };
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .cross_align(Alignment::center())
        .spacing(6.)
        .padding((8., 0.))
        .child(
            label()
                .width(Size::flex(1.))
                .font_weight(FontWeight::BOLD)
                .text(format_amount(exit.amount_sat as i64, unit)),
        )
        .child(status)
}

/// Sweeps expired deposits and exited VTXOs to an onchain address.
#[derive(PartialEq)]
struct Claim;

impl Component for Claim {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let settings = use_settings();
        let unit = settings.read().unit;
        let network = Network::CURRENT;
        let mut estimate = use_state(|| Load::<ClaimEstimate>::Idle);
        let mut error = use_state(|| None::<String>);
        let onchain_address = wallet
            .snapshot()
            .map(|s| s.onchain_address)
            .unwrap_or_default();
        let mut destination = use_state(|| onchain_address.clone());
        let claimable = wallet.snapshot().map_or(0, |s| s.claimable_sat);
        let busy = wallet.busy();

        let mut check = move || {
            let Some(backend) = wallet.backend() else {
                return;
            };
            estimate.set(Load::Loading);
            spawn(async move {
                estimate.set(match backend.estimate_claim().await {
                    Ok(e) => Load::Ready(e),
                    Err(e) => Load::Failed(e),
                });
            });
        };
        use_hook(move || {
            if claimable > 0 {
                check();
            }
        });

        let summary = match estimate.read().clone() {
            Load::Idle => None,
            Load::Loading => Some(hint("Looking for claimable outputs…").into_element()),
            Load::Failed(e) => Some(banner(e, NEGATIVE).into_element()),
            Load::Ready(e) if e.inputs == 0 => {
                Some(hint("Nothing can be claimed yet.").into_element())
            }
            Load::Ready(e) => Some(
                rect()
                    .width(Size::fill())
                    .child(kv_row(
                        format!("{} outputs", e.inputs),
                        format_amount(e.total_sat as i64, unit),
                    ))
                    .child(kv_row(
                        "Network fee",
                        format!("≈ {}", format_amount(e.fee_sat as i64, unit)),
                    ))
                    .child(kv_row(
                        "You receive",
                        format_amount(e.receive_sat() as i64, unit),
                    ))
                    .into_element(),
            ),
        };
        let ready =
            matches!(&*estimate.read(), Load::Ready(e) if e.inputs > 0 && e.receive_sat() >= 546);

        rect()
            .width(Size::fill())
            .spacing(8.)
            .padding((10., 0., 10., 0.))
            .child(hint("Deposits that missed their batch window and VTXOs past their exit delay are spent straight onchain, without the server."))
            .maybe_child(summary)
            .child(label().text("Send to"))
            .child(
                Input::new(destination)
                    .width(Size::fill())
                    .placeholder("Bitcoin address"),
            )
            .child(text_button("Use my onchain wallet", ACCENT, move || {
                destination.set(onchain_address.clone())
            }))
            .maybe_child(error.read().clone().map(|e| banner(e, NEGATIVE)))
            .child(
                Button::new()
                    .cursor(CursorIcon::Pointer)
                    .expanded()
                    .width(Size::fill())
                    .on_press(move |_| check())
                    .child("Check claimable outputs"),
            )
            .child(
                Button::new()
                    .cursor(CursorIcon::Pointer)
                    .expanded()
                    .width(Size::fill())
                    .filled()
                    .enabled(ready && !busy)
                    .on_press(move |_| {
                        match parse_onchain_address(destination.read().trim(), network.bitcoin()) {
                            Ok(address) => {
                                error.set(None);
                                claim(wallet, address);
                                estimate.set(Load::Idle);
                            }
                            Err(e) => error.set(Some(e)),
                        }
                    })
                    .child("Claim"),
            )
    }
}

fn claim(wallet: Wallet, address: bitcoin::Address) {
    wallet.run(OpKind::Claim, move |b| async move {
        b.claim(address).await.map(Some)
    });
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
                .text(format!(
                    "Expires {} ({})",
                    format_time(vtxo.expires_at),
                    format_relative(vtxo.expires_at)
                )),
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
    let status = match output.status {
        BoardingStatus::Unconfirmed => pill("Unconfirmed", ACCENT),
        BoardingStatus::Settleable => pill(format!("{} conf", output.confirmations), POSITIVE),
        BoardingStatus::Expired => pill("Missed window", NEGATIVE),
    };
    let deadline = match (output.status, output.deadline) {
        (BoardingStatus::Settleable, Some(t)) => {
            Some(format!("Must join a batch {}", format_relative(t)))
        }
        (BoardingStatus::Expired, _) => Some("Claim it back onchain below".to_string()),
        (BoardingStatus::Unconfirmed, _) => {
            Some("Settles automatically once confirmed".to_string())
        }
        _ => None,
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
                .child(status),
        )
        .maybe_child(deadline.map(|text| {
            label()
                .font_size(12.)
                .color(colors.text_secondary)
                .text(text)
        }))
        .child(
            SelectableText::new()
                .font_size(12.)
                .font_family("monospace")
                .color(colors.text_secondary)
                .span(output.outpoint.clone()),
        )
}
