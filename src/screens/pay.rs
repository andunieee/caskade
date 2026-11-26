use freya::{icons::lucide, prelude::*, router::RouterContext};

use crate::{
    app::Route,
    ark::{DestinationKind, parse_ark_address, parse_onchain_address},
    format::*,
    state::Network,
    ui::*,
    wallet::{OpKind, OpState, Wallet, use_wallet},
};

/// The smallest output an onchain address accepts.
const ONCHAIN_DUST_SAT: u64 = 546;

#[derive(Clone, PartialEq)]
enum Step {
    Amount,
    Review,
}

/// A fee estimate that is loading, known, or failed.
#[derive(Clone, PartialEq)]
enum Fee {
    Loading,
    Known(u64),
    Failed(String),
}

impl Fee {
    fn known(&self) -> Option<u64> {
        match self {
            Fee::Known(fee) => Some(*fee),
            _ => None,
        }
    }
}

#[derive(PartialEq)]
pub struct PayScreen {
    pub kind: String,
    pub address: String,
    /// Amount requested by a BIP21 link, 0 when none.
    pub amount: u64,
}

impl Component for PayScreen {
    fn render(&self) -> impl IntoElement {
        let settings = use_settings();
        let fiat = use_fiat();
        let wallet = use_wallet();
        let unit = settings.read().unit;
        let network = Network::CURRENT;
        let kind = DestinationKind::from_id(&self.kind).unwrap_or(DestinationKind::Ark);
        let onchain = kind == DestinationKind::Onchain;
        let requested = (self.amount > 0).then_some(self.amount);

        let mut step = use_state(|| Step::Amount);
        let mut input = use_state(|| requested.map(|a| amount_input(a, unit)).unwrap_or_default());
        let mut my_op = use_state(|| None::<u64>);
        let mut busy_error = use_state(|| None::<String>);
        // Fee when sending everything, to know the maximum; and for the amount under review.
        let mut max_fee = use_state(|| Fee::Loading);
        let mut fee = use_state(|| Fee::Loading);
        let colors = palette();
        let address = self.address.clone();

        let snapshot = wallet.snapshot();
        let available = snapshot.as_ref().map_or(0, |s| {
            if onchain {
                s.batch_inputs_sat()
            } else {
                s.spendable_sat()
            }
        });
        let dust = snapshot.as_ref().map_or(0, |s| s.server.dust_sat);
        let minimum = if onchain {
            snapshot
                .as_ref()
                .and_then(|s| s.server.utxo_min_sat)
                .unwrap_or(0)
                .max(dust)
                .max(ONCHAIN_DUST_SAT)
        } else {
            dust
        };

        // The fee of a collaborative exit comes out of the change, so the maximum is lower.
        use_side_effect_with_deps(&(available, onchain), {
            let address = address.clone();
            move |(available, onchain)| {
                let (available, onchain) = (*available, *onchain);
                if !onchain || available == 0 {
                    return;
                }
                let (Some(backend), Ok(destination)) = (
                    wallet.backend(),
                    parse_onchain_address(&address, network.bitcoin()),
                ) else {
                    return;
                };
                spawn(async move {
                    match backend.estimate_offboard_fee(destination, available).await {
                        Ok(f) => max_fee.set(Fee::Known(f)),
                        Err(e) => max_fee.set(Fee::Failed(e)),
                    }
                });
            }
        });
        let max = if onchain {
            max_fee.read().known().map(|f| available.saturating_sub(f))
        } else {
            Some(available)
        };

        // The operation this screen started, once the user confirmed.
        let operation = wallet.operation().filter(|op| Some(op.id) == my_op());
        if let Some(op) = &operation {
            match &op.state {
                OpState::Done(txid) => {
                    return sent(
                        wallet,
                        op.id,
                        format_amount(parse_amount(&input.read(), unit).unwrap_or(0) as i64, unit),
                        &address,
                        txid.clone().unwrap_or_default(),
                        onchain,
                    )
                    .into_element();
                }
                OpState::Running => {
                    return rect()
                        .expanded()
                        .center()
                        .spacing(14.)
                        .padding(24.)
                        .child(icon_badge(lucide::loader(), 96., ACCENT, ACCENT.with_a(40)))
                        .child(
                            label()
                                .font_size(22.)
                                .font_weight(FontWeight::BOLD)
                                .text(op.kind.running_text()),
                        )
                        .child(
                            paragraph()
                                .width(Size::fill())
                                .text_align(TextAlign::Center)
                                .color(colors.text_secondary)
                                .span(if onchain {
                                    "Onchain payments join the next Ark batch, which can take a minute. You can leave this screen, the payment keeps going."
                                } else {
                                    "This only takes a moment."
                                }),
                        )
                        .into_element();
                }
                OpState::Failed(_) => {}
            }
        }

        let value = parse_amount(&input.read(), unit).unwrap_or(0);

        if *step.read() == Step::Amount {
            let problem = if value > available {
                Some(format!(
                    "Only {} available",
                    format_amount(available as i64, unit)
                ))
            } else if value > 0 && value < minimum {
                Some(format!(
                    "Minimum is {}",
                    format_amount(minimum as i64, unit)
                ))
            } else if onchain && max.is_some_and(|max| value > max) {
                Some(format!(
                    "With the fee, at most {} can be sent",
                    format_amount(max.unwrap_or(0) as i64, unit)
                ))
            } else if onchain && value > 0 {
                // The change stays in Ark and must not be dust.
                max.map(|max| max - value)
                    .filter(|change| *change > 0 && *change < dust)
                    .map(|change| {
                        format!(
                            "That leaves {} in Ark, below the dust limit. Send the maximum or leave at least {}.",
                            format_amount(change as i64, unit),
                            format_amount(dust as i64, unit)
                        )
                    })
            } else {
                None
            };
            let press = move |key: PadKey| {
                let next = press_key(&input.read(), key, unit);
                input.set_if_modified(next);
            };
            let shown = if input.read().is_empty() {
                format_amount(0, unit)
            } else {
                match unit {
                    crate::state::Unit::Sats => format_amount(value as i64, unit),
                    crate::state::Unit::Btc => format!("₿{}", input.read()),
                }
            };
            let hint = problem.clone().unwrap_or_else(|| {
                let to = format!("To {}", shorten(&address, 10, 6));
                match requested {
                    Some(r) => format!("{to} · requested {}", format_amount(r as i64, unit)),
                    None => to,
                }
            });

            return rect()
                .expanded()
                .content(Content::flex())
                .child(page_header(
                    if onchain { "Send onchain" } else { "Send" },
                    true,
                ))
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::flex(1.))
                        .center()
                        .spacing(6.)
                        .padding((0., 16.))
                        .child(
                            label()
                                .font_size(44.)
                                .font_weight(FontWeight::BOLD)
                                .color(if value == 0 {
                                    colors.text_placeholder
                                } else {
                                    colors.text_primary
                                })
                                .text(shown),
                        )
                        .child(
                            label()
                                .color(colors.text_secondary)
                                .text(fiat.approx(value as i64)),
                        )
                        .child(
                            paragraph()
                                .width(Size::fill())
                                .text_align(TextAlign::Center)
                                .font_size(13.)
                                .color(if problem.is_some() {
                                    NEGATIVE
                                } else {
                                    colors.text_secondary
                                })
                                .span(hint),
                        )
                        .child(
                            Chip::new()
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |_| {
                                    if let Some(max) = max {
                                        input.set(amount_input(max, unit));
                                    }
                                })
                                .child(match max {
                                    Some(max) => format!("Max {}", format_amount(max as i64, unit)),
                                    None => "Max …".to_string(),
                                }),
                        ),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .padding((0., 16., 16., 16.))
                        .spacing(8.)
                        .children(keypad(unit).map(|row| {
                            rect()
                                .horizontal()
                                .width(Size::fill())
                                .content(Content::flex())
                                .spacing(8.)
                                .children(row.map(|key| keypad_button(key, press)))
                        }))
                        .child(
                            rect().width(Size::fill()).padding((8., 0., 0., 0.)).child(
                                Button::new()
                                    .cursor(CursorIcon::Pointer)
                                    .expanded()
                                    .width(Size::fill())
                                    .filled()
                                    .enabled(value > 0 && problem.is_none())
                                    .on_press({
                                        let address = address.clone();
                                        move |_| {
                                            step.set(Step::Review);
                                            if !onchain {
                                                return;
                                            }
                                            fee.set(Fee::Loading);
                                            let Some(backend) = wallet.backend() else {
                                                return;
                                            };
                                            let Ok(destination) =
                                                parse_onchain_address(&address, network.bitcoin())
                                            else {
                                                return;
                                            };
                                            spawn(async move {
                                                match backend
                                                    .estimate_offboard_fee(destination, value)
                                                    .await
                                                {
                                                    Ok(f) => fee.set(Fee::Known(f)),
                                                    Err(e) => fee.set(Fee::Failed(e)),
                                                }
                                            });
                                        }
                                    })
                                    .child("Continue"),
                            ),
                        ),
                )
                .into_element();
        }

        let failure = operation.and_then(|op| match op.state {
            OpState::Failed(error) => Some(error),
            _ => None,
        });
        let fee_now = fee.read().clone();
        let fee_text = if onchain {
            match &fee_now {
                Fee::Loading => "Estimating…".to_string(),
                Fee::Known(f) => format_amount(*f as i64, unit),
                Fee::Failed(_) => "Unknown".to_string(),
            }
        } else {
            "None".to_string()
        };
        let fee_problem = match (&fee_now, onchain) {
            (Fee::Failed(e), true) => Some(format!("Could not estimate the fee: {e}")),
            (Fee::Known(f), true) if value + f > available => {
                Some("Not enough funds to cover the amount and the fee.".to_string())
            }
            _ => None,
        };
        let ready = !onchain || (fee_now.known().is_some() && fee_problem.is_none());
        let busy = wallet.busy();

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Confirm payment", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(20.)
                    .maybe_child(failure.map(|error| {
                        status_hero(
                            lucide::circle_alert(),
                            NEGATIVE,
                            "Payment failed",
                            Some(error),
                        )
                    }))
                    .child(
                        rect()
                            .width(Size::fill())
                            .center()
                            .spacing(6.)
                            .padding((18., 0.))
                            .child(icon_badge(
                                lucide::arrow_up_right(),
                                56.,
                                ACCENT,
                                ACCENT.with_a(40),
                            ))
                            .child(
                                label()
                                    .font_size(34.)
                                    .font_weight(FontWeight::BOLD)
                                    .text(format_amount(value as i64, unit)),
                            )
                            .child(label().color(colors.text_secondary).text(fiat.approx(value as i64))),
                    )
                    .child(section(
                        "Details",
                        rect()
                            .width(Size::fill())
                            .child(kv_row(
                                "Network",
                                if onchain { "Onchain, via the next batch" } else { "Ark, instant" },
                            ))
                            .child(divider())
                            .child(kv_row("Pay to", shorten(&address, 12, 8)))
                            .child(divider())
                            .child(kv_row("Fee", fee_text))
                            .maybe_child(fee_now.known().filter(|_| onchain).map(|f| {
                                rect()
                                    .width(Size::fill())
                                    .child(divider())
                                    .child(kv_row("Total", format_amount((value + f) as i64, unit)))
                            })),
                    ))
                    .child(section(
                        "Address",
                        SelectableText::new()
                            .width(Size::fill())
                            .padding((10., 0.))
                            .font_size(12.)
                            .font_family("monospace")
                            .color(colors.text_secondary)
                            .span(address.clone()),
                    ))
                    .maybe_child(onchain.then(|| {
                        paragraph()
                            .width(Size::fill())
                            .font_size(13.)
                            .color(colors.text_secondary)
                            .span("The fee is taken from the coins left in Ark, the recipient gets the full amount.")
                    }))
                    .maybe_child(fee_problem.map(|e| banner(e, NEGATIVE)))
                    .maybe_child(busy_error.read().clone().map(|e| banner(e, NEGATIVE)))
                    .maybe_child((busy && my_op().is_none()).then(|| {
                        banner("Another wallet operation is running. Wait for it to finish.", ACCENT)
                    }))
                    .child(
                        Button::new()
                            .cursor(CursorIcon::Pointer)
                            .expanded()
                            .width(Size::fill())
                            .filled()
                            .enabled(ready && !busy)
                            .on_press(move |_| {
                                let bitcoin_network = network.bitcoin();
                                let started = if onchain {
                                    match parse_onchain_address(&address, bitcoin_network) {
                                        Ok(destination) => wallet.run(OpKind::Offboard, move |backend| async move {
                                            backend.offboard(destination, value).await.map(Some)
                                        }),
                                        Err(e) => {
                                            busy_error.set(Some(e));
                                            return;
                                        }
                                    }
                                } else {
                                    match parse_ark_address(&address, bitcoin_network) {
                                        Ok(destination) => wallet.run(OpKind::Send, move |backend| async move {
                                            backend.send(destination, value).await.map(Some)
                                        }),
                                        Err(e) => {
                                            busy_error.set(Some(e));
                                            return;
                                        }
                                    }
                                };
                                match started {
                                    Some(id) => {
                                        busy_error.set(None);
                                        my_op.set(Some(id));
                                    }
                                    None => busy_error.set(Some(
                                        "Another wallet operation is running. Wait for it to finish.".to_string(),
                                    )),
                                }
                            })
                            .child("Confirm & pay"),
                    ),
            )
            .into_element()
    }
}

fn sent(
    wallet: Wallet,
    id: u64,
    amount: String,
    address: &str,
    txid: String,
    onchain: bool,
) -> Rect {
    let colors = palette();
    rect()
        .expanded()
        .center()
        .spacing(14.)
        .padding(24.)
        .child(icon_badge(
            lucide::check(),
            96.,
            POSITIVE,
            POSITIVE.with_a(40),
        ))
        .child(
            label()
                .font_size(24.)
                .font_weight(FontWeight::BOLD)
                .text("Payment sent"),
        )
        .child(
            label()
                .color(colors.text_secondary)
                .text(format!("{amount} to {}", shorten(address, 10, 6))),
        )
        .child(
            rect()
                .width(Size::fill())
                .padding((0., 8.))
                .child(copyable_row(
                    if onchain {
                        "Batch transaction"
                    } else {
                        "Ark transaction"
                    },
                    &txid,
                )),
        )
        .child(
            rect()
                .width(Size::px(220.))
                .padding((16., 0., 0., 0.))
                .child(
                    Button::new()
                        .cursor(CursorIcon::Pointer)
                        .expanded()
                        .width(Size::fill())
                        .filled()
                        .on_press(move |_| {
                            wallet.dismiss_operation(id);
                            let _ = RouterContext::get().replace(Route::Home);
                        })
                        .child("Done"),
                ),
        )
}
