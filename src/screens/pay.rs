use freya::{
    icons::lucide,
    prelude::*,
    router::RouterContext,
};

use crate::{
    app::Route,
    ark::parse_ark_address,
    format::*,
    ui::*,
    wallet::use_wallet,
};

const MAX_DIGITS: usize = 10;

#[derive(Clone, PartialEq)]
enum Step {
    Amount,
    Review,
    Sending,
    Sent(String),
    Failed(String),
}

#[derive(PartialEq)]
pub struct PayScreen {
    pub address: String,
}

impl Component for PayScreen {
    fn render(&self) -> impl IntoElement {
        let settings = use_settings();
        let wallet = use_wallet();
        let mut step = use_state(|| Step::Amount);
        let mut amount = use_state(|| 0u64);
        let (unit, currency) = {
            let s = settings.read();
            (s.unit, s.currency)
        };
        let colors = palette();
        let address = self.address.clone();
        let available = wallet.snapshot().map_or(0, |s| s.confirmed_sat + s.pre_confirmed_sat);
        let dust = wallet.snapshot().map_or(0, |s| s.server.dust_sat);

        match step.read().clone() {
            Step::Sent(txid) => {
                return rect()
                    .expanded()
                    .center()
                    .spacing(14.)
                    .padding(24.)
                    .child(icon_badge(lucide::check(), 96., POSITIVE, POSITIVE.with_a(40)))
                    .child(
                        label()
                            .font_size(24.)
                            .font_weight(FontWeight::BOLD)
                            .text("Payment sent"),
                    )
                    .child(label().color(colors.text_secondary).text(format!(
                        "{} to {}",
                        format_amount(amount() as i64, unit),
                        shorten(&address, 10, 6)
                    )))
                    .child(
                        SelectableText::new()
                            .font_size(12.)
                            .color(colors.text_secondary)
                            .span(format!("Transaction {}", shorten(&txid, 10, 8))),
                    )
                    .child(
                        rect().width(Size::px(220.)).padding((16., 0., 0., 0.)).child(
                            Button::new()
                                .expanded()
                                .width(Size::fill())
                                .filled()
                                .on_press(move |_| {
                                    spawn(wallet.refresh());
                                    let _ = RouterContext::get().replace(Route::Home);
                                })
                                .child("Done"),
                        ),
                    )
                    .into_element();
            }
            Step::Amount => {
                let value = amount();
                let press_key = move |key: PadKey| {
                    let current = amount();
                    let next = match key {
                        PadKey::Digit(d) if current.to_string().len() < MAX_DIGITS => current * 10 + d,
                        PadKey::DoubleZero if current.to_string().len() + 2 <= MAX_DIGITS => {
                            current * 100
                        }
                        PadKey::Backspace => current / 10,
                        _ => current,
                    };
                    amount.set_if_modified(next);
                };
                let problem = if value > available {
                    Some(format!("Only {} available", format_amount(available as i64, unit)))
                } else if value > 0 && value < dust {
                    Some(format!("Minimum is {}", format_amount(dust as i64, unit)))
                } else {
                    None
                };

                return rect()
                    .expanded()
                    .content(Content::flex())
                    .child(page_header("Send", true))
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::flex(1.))
                            .center()
                            .spacing(6.)
                            .child(
                                label()
                                    .font_size(44.)
                                    .font_weight(FontWeight::BOLD)
                                    .color(if value == 0 {
                                        colors.text_placeholder
                                    } else {
                                        colors.text_primary
                                    })
                                    .text(format_amount(value as i64, unit)),
                            )
                            .child(
                                label()
                                    .color(colors.text_secondary)
                                    .text(format!("≈ {}", format_fiat(value as i64, currency))),
                            )
                            .child(
                                label()
                                    .font_size(13.)
                                    .color(if problem.is_some() {
                                        NEGATIVE
                                    } else {
                                        colors.text_secondary
                                    })
                                    .text(problem.clone().unwrap_or_else(|| {
                                        format!(
                                            "To {}",
                                            shorten(&address, 10, 6)
                                        )
                                    })),
                            )
                            .child(
                                Chip::new()
                                    .on_press(move |_| amount.set(available))
                                    .child(format!(
                                        "Max {}",
                                        format_amount(available as i64, unit)
                                    )),
                            ),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding((0., 16., 16., 16.))
                            .spacing(8.)
                            .children(KEYPAD.map(|row| {
                                rect()
                                    .horizontal()
                                    .width(Size::fill())
                                    .content(Content::flex())
                                    .spacing(8.)
                                    .children(row.map(|key| keypad_button(key, press_key)))
                            }))
                            .child(
                                rect().width(Size::fill()).padding((8., 0., 0., 0.)).child(
                                    Button::new()
                                        .expanded()
                                        .width(Size::fill())
                                        .filled()
                                        .enabled(value > 0 && problem.is_none())
                                        .on_press(move |_| step.set(Step::Review))
                                        .child("Continue"),
                                ),
                            ),
                    )
                    .into_element();
            }
            Step::Review | Step::Sending | Step::Failed(_) => {}
        }

        let sending = *step.read() == Step::Sending;
        let failure = match step.read().clone() {
            Step::Failed(error) => Some(error),
            _ => None,
        };
        let value = amount();

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Confirm payment", true))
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
                            .child(
                                label()
                                    .color(colors.text_secondary)
                                    .text(format!("≈ {}", format_fiat(value as i64, currency))),
                            ),
                    )
                    .child(section(
                        "Details",
                        rect()
                            .width(Size::fill())
                            .child(kv_row("Network", "Ark (offchain)"))
                            .child(divider())
                            .child(kv_row("Pay to", shorten(&address, 12, 8))),
                    ))
                    .child(section(
                        "Address",
                        SelectableText::new()
                            .width(Size::fill())
                            .padding((10., 0.))
                            .font_size(12.)
                            .color(colors.text_secondary)
                            .span(address.clone()),
                    ))
                    .maybe_child(failure.map(|error| {
banner(format!("Payment failed: {error}"), NEGATIVE)
                    }))
                    .child(
                        Button::new()
                            .expanded()
                            .width(Size::fill())
                            .filled()
                            .enabled(!sending)
                            .on_press(move |_| {
                                let Some(backend) = wallet.backend() else {
                                    step.set(Step::Failed("Wallet is not connected".to_string()));
                                    return;
                                };
                                let address = match parse_ark_address(&address) {
                                    Ok(address) => address,
                                    Err(error) => {
                                        step.set(Step::Failed(error));
                                        return;
                                    }
                                };
                                step.set(Step::Sending);
                                spawn(async move {
                                    match backend.send(address, amount()).await {
                                        Ok(txid) => step.set(Step::Sent(txid)),
                                        Err(error) => step.set(Step::Failed(error)),
                                    }
                                });
                            })
                            .child(if sending { "Sending…" } else { "Confirm & pay" }),
                    ),
            )
            .into_element()
    }
}
