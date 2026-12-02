use freya::{animation::*, icons::lucide, prelude::*, router::RouterContext};

use crate::{
    app::Route,
    ark::{HistoryEntry, TxKind},
    cassis::store::{Direction, Payment, PaymentStatus},
    format::*,
    icons::server_icon,
    motion::{Appear, Pulse, on_creation, use_press},
    ui::*,
    wallet::{OpState, Status, use_wallet},
};

/// How many transactions the home screen shows; the Activity screen has them all.
const LATEST: usize = 5;

/// How far apart the rows of a list come in, and how many of them do before the rest come in
/// together.
const STAGGER_MS: u64 = 40;
const STAGGERED: usize = 10;

/// The two ends of the balance card's gradient.
const CARD_FROM: Color = Color::from_rgb(167, 125, 250);
const CARD_TO: Color = Color::from_rgb(101, 52, 214);

/// The orders the activity shows payments by, for screenshots: the wallet there is not on Cassis.
#[cfg(test)]
#[derive(Clone)]
pub struct DemoOrders(pub Vec<crate::cassis::store::Order>);

#[derive(PartialEq)]
pub struct HomeScreen;

impl Component for HomeScreen {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let transactions = wallet.snapshot().map(|s| s.history).unwrap_or_default();

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding((0., 16., 24., 16.))
                    .spacing(20.)
                    .child(TopBar)
                    .child(ErrorBanner)
                    .child(Reminders)
                    .child(BalanceCard)
                    .child(action_row())
                    .child(LockedHtlcs)
                    .child(
                        rect()
                            .width(Size::fill())
                            .spacing(4.)
                            .child(
                                rect()
                                    .horizontal()
                                    .width(Size::fill())
                                    .cross_align(Alignment::center())
                                    .padding((0., 4., 4., 4.))
                                    .spacing(4.)
                                    .cursor(CursorIcon::Pointer)
                                    .on_press(|_| {
                                        RouterContext::get().push(Route::Activity);
                                    })
                                    .child(
                                        label()
                                            .font_size(18.)
                                            .font_weight(FontWeight::BOLD)
                                            .text("Latest activity"),
                                    )
                                    .child(icon(
                                        lucide::chevron_right(),
                                        20.,
                                        palette().text_secondary,
                                    )),
                            )
                            .child(TransactionList {
                                transactions: transactions.into_iter().take(LATEST).collect(),
                            }),
                    ),
            )
    }
}

/// Every transaction of the history, newest first.
#[derive(PartialEq)]
pub struct ActivityScreen;

impl Component for ActivityScreen {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let transactions = wallet.snapshot().map(|s| s.history).unwrap_or_default();
        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Activity", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((0., 16., 24., 16.))
                    .child(TransactionList { transactions }),
            )
    }
}

#[derive(PartialEq)]
struct TransactionList {
    transactions: Vec<HistoryEntry>,
}

impl Component for TransactionList {
    fn render(&self) -> impl IntoElement {
        rect()
            .width(Size::fill())
            .children(self.transactions.iter().enumerate().map(|(i, tx)| {
                Appear::new(TransactionRow { tx: tx.clone() })
                    .delay(STAGGER_MS * i.min(STAGGERED) as u64)
                    .key(&tx.txid)
            }))
            .maybe(self.transactions.is_empty(), |el| {
                el.child(
                    label()
                        .width(Size::fill())
                        .text_align(TextAlign::Center)
                        .padding((24., 0.))
                        .color(palette().text_secondary)
                        .text("No transactions yet"),
                )
            })
    }
}

/// The coins locked in the HTLCs of Cassis payments, until the payee claims them or the wallet
/// takes them back.
#[derive(PartialEq)]
struct LockedHtlcs;

impl Component for LockedHtlcs {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let unit = use_settings().read().unit;
        let colors = palette();
        // Read with the snapshot, so the list follows the payments as they settle.
        let _ = wallet.snapshot();
        let pending = wallet
            .cassis()
            .map(|c| c.pending_htlcs())
            .unwrap_or_default();
        if pending.is_empty() {
            return rect().into_element();
        }
        let now = jiff::Timestamp::now().as_second();
        let row = |payment: &Payment| {
            let txid = payment.txid.clone().unwrap_or_default();
            let title = payment
                .peer
                .clone()
                .or_else(|| payment.description.clone())
                .unwrap_or_else(|| "Cassis payment".to_string());
            let state = match (payment.status, payment.refund_at) {
                (PaymentStatus::Failed, Some(at)) if (at as i64) > now => {
                    format!("Failed, taken back {}", format_relative(at as i64))
                }
                (PaymentStatus::Failed, _) => "Failed, being taken back".to_string(),
                (_, Some(at)) if payment.likely_failed() => format!(
                    "Pending, likely failed, refund opens {}",
                    format_relative(at as i64)
                ),
                (_, None) if payment.likely_failed() => "Pending, likely failed".to_string(),
                (_, Some(at)) => format!(
                    "Waiting for the payee, refund opens {}",
                    format_relative(at as i64)
                ),
                (_, None) => "Waiting for the payee".to_string(),
            };
            rect()
                .key(&payment.payment_hash)
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .cross_align(Alignment::center())
                .spacing(12.)
                .padding((8., 0.))
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| {
                    let _ = RouterContext::get().push(Route::Transaction { txid: txid.clone() });
                })
                .child(icon_badge(lucide::lock(), 36., ACCENT, ACCENT.with_a(36)))
                .child(
                    rect()
                        .width(Size::flex(1.))
                        .spacing(3.)
                        .child(
                            label()
                                .font_weight(FontWeight::BOLD)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .text(title),
                        )
                        .child(
                            label()
                                .font_size(12.)
                                .color(colors.text_secondary)
                                .text(state),
                        ),
                )
                .child(
                    label()
                        .font_weight(FontWeight::BOLD)
                        .text(format_amount(payment.locked_sat as i64, unit)),
                )
                .into_element()
        };
        section(
            "Locked in Cassis HTLCs",
            rect().width(Size::fill()).children(pending.iter().map(row)),
        )
        .into_element()
    }
}

#[derive(PartialEq)]
struct TopBar;

impl Component for TopBar {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let wallet = use_wallet();
        let (dot, status) = {
            let model = wallet.model.read();
            connection_label(&model.status, model.refreshing)
        };

        rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::flex())
            .padding((14., 0., 0., 0.))
            .cross_align(Alignment::center())
            .spacing(10.)
            .child(icon_badge(lucide::layers(), 36., Color::WHITE, ACCENT))
            .child(
                label()
                    .width(Size::flex(1.))
                    .font_size(22.)
                    .font_weight(FontWeight::BOLD)
                    .text("Caskade"),
            )
            .child(
                rect()
                    .horizontal()
                    .spacing(6.)
                    .cross_align(Alignment::center())
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| {
                        if wallet.model.read().status == Status::Ready {
                            spawn(wallet.refresh());
                        } else {
                            wallet.reconnect();
                        }
                    })
                    .child({
                        let dot_rect = rect()
                            .width(Size::px(8.))
                            .height(Size::px(8.))
                            .corner_radius(4.)
                            .background(dot);
                        // Pulses while connecting or syncing, still once there.
                        if dot == POSITIVE {
                            dot_rect.into_element()
                        } else {
                            Pulse {
                                content: dot_rect.into_element(),
                                size: 8.,
                                reach: 6.,
                                color: dot,
                            }
                            .into_element()
                        }
                    })
                    .child(
                        label()
                            .font_size(12.)
                            .color(colors.text_secondary)
                            .text(status),
                    ),
            )
    }
}

/// Shows why the wallet is not usable, with the server error as is.
#[derive(PartialEq)]
struct ErrorBanner;

impl Component for ErrorBanner {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let message = {
            let model = wallet.model.read();
            match &model.status {
                Status::Failed(error) => Some(format!("Could not connect: {error}")),
                _ => model
                    .refresh_error
                    .as_ref()
                    .map(|error| format!("Could not sync: {error}")),
            }
        };

        rect()
            .width(Size::fill())
            .maybe_child(message.map(|message| banner(message, NEGATIVE)))
    }
}

/// Things that need the user's attention: backups, running operations and expiring coins.
#[derive(PartialEq)]
struct Reminders;

impl Component for Reminders {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let (_backed_up, operation, snapshot) = {
            let model = wallet.model.read();
            (
                model.backed_up,
                model.operation.clone(),
                model.snapshot.clone(),
            )
        };
        let now = jiff::Timestamp::now().as_second();

        let operation = operation.and_then(|op| {
            let id = op.id;
            match op.state {
                OpState::Running if op.kind.joins_batch() => Some(banner(
                    format!("{} This can take a minute.", op.kind.running_text()),
                    ACCENT,
                )),
                OpState::Running => Some(banner(op.kind.running_text(), ACCENT)),
                OpState::Failed(error) if op.automatic => Some(tappable_banner(
                    format!(
                        "Automatic renewal failed: {error} It will be retried. Tap to dismiss."
                    ),
                    NEGATIVE,
                    move || wallet.dismiss_operation(id),
                )),
                _ => None,
            }
        });

        // Expired coins can still be recovered with the server's help, but should not linger.
        let expiry = snapshot.as_ref().and_then(|s| {
            if s.recoverable_sat > 0 {
                return Some(banner(
                    "Some of your coins expired. They are being recovered in the next batch.",
                    ACCENT,
                ));
            }
            s.soonest_expiry().filter(|t| t - now < 86_400).map(|t| {
                banner(
                    format!(
                        "Some coins expire {}. Keep the app open so they can be renewed.",
                        format_relative(t)
                    ),
                    NEGATIVE,
                )
            })
        });

        let claimable = snapshot.filter(|s| s.claimable_sat > 0).map(|s| {
            tappable_banner(
                format!(
                    "{} can be claimed onchain. Tap to open Internals.",
                    format_amount(s.claimable_sat as i64, crate::state::Unit::Sats)
                ),
                ACCENT,
                || {
                    let _ = RouterContext::get().replace(Route::Internals);
                },
            )
        });

        rect()
            .width(Size::fill())
            .spacing(10.)
            .maybe_child(operation)
            .maybe_child(expiry)
            .maybe_child(claimable)
    }
}

#[derive(PartialEq)]
struct BalanceCard;

impl Component for BalanceCard {
    fn render(&self) -> impl IntoElement {
        let settings = use_settings();
        let fiat = use_fiat();
        let unit = settings.read().unit;

        let wallet = use_wallet();
        let snapshot = wallet.snapshot();
        let balance_sat = snapshot.as_ref().map_or(0, |s| s.offchain_sat() as i64);

        // Funds outside the Ark balance, each with what happens to them.
        let mut extras = Vec::new();
        if let Some(s) = &snapshot {
            if s.boarding_sat > 0 {
                extras.push((
                    lucide::clock(),
                    format!(
                        "{} deposit waiting to settle",
                        format_amount(s.boarding_sat as i64, unit)
                    ),
                ));
            }
            if s.onchain_sat > 0 {
                extras.push((
                    lucide::link(),
                    format!(
                        "{} in the onchain wallet",
                        format_amount(s.onchain_sat as i64, unit)
                    ),
                ));
            }
            if s.claimable_sat > 0 {
                extras.push((
                    lucide::download(),
                    format!(
                        "{} ready to claim onchain",
                        format_amount(s.claimable_sat as i64, unit)
                    ),
                ));
            }
        }

        // The balance counts its way to a new amount, and a band of light sweeps across the
        // card when it shows and each time the amount changes.
        let balances = use_previous_and_current(balance_sat);
        let count = use_animation(move |conf| {
            conf.on_change(OnChange::Rerun);
            let _ = balances.read();
            AnimNum::new(0., 1.)
                .time(900)
                .ease(Ease::Out)
                .function(Function::Expo)
        });
        let shine = use_animation(move |conf| {
            conf.on_creation(on_creation());
            conf.on_change(OnChange::Rerun);
            let _ = balances.read();
            AnimNum::new(-30., 130.)
                .time(1400)
                .ease(Ease::InOut)
                .function(Function::Sine)
        });
        let (from, to) = *balances.read();
        let progress = count.get().value() as f64;
        let shown_sat = if progress >= 1. || from == to {
            to
        } else {
            from + ((to - from) as f64 * progress).round() as i64
        };

        // Until the first snapshot arrives there is no balance to show, not a zero one.
        let (main, fiat_text) = if snapshot.is_some() {
            (format_amount(shown_sat, unit), fiat.approx(shown_sat))
        } else {
            ("Loading…".to_string(), String::new())
        };

        rect()
            .width(Size::fill())
            .padding(22.)
            .spacing(6.)
            .corner_radius(24.)
            .background(card_gradient(shine.get().value()))
            .shadow((0., 10., 28., -10., CARD_TO.with_a(140)))
            .color(Color::WHITE)
            .child(
                label()
                    .font_size(34.)
                    .font_weight(FontWeight::BOLD)
                    .text(main),
            )
            .child(
                label()
                    .font_size(15.)
                    .color(Color::from_af32rgb(0.85, 255, 255, 255))
                    .text(fiat_text),
            )
            .children(extras.into_iter().enumerate().map(|(i, (bytes, text))| {
                rect()
                    .margin((if i == 0 { 10. } else { 0. }, 0., 0., 0.))
                    .horizontal()
                    .spacing(6.)
                    .cross_align(Alignment::center())
                    .padding((5., 10.))
                    .corner_radius(99.)
                    .background(Color::from_af32rgb(0.2, 0, 0, 0))
                    .child(icon(bytes, 14., Color::WHITE))
                    .child(label().font_size(12.).text(text))
            }))
    }
}

/// The balance card's gradient, lit by a band of light `shine` percent of the way across it.
fn card_gradient(shine: f32) -> LinearGradient {
    const BAND: f32 = 18.;
    let at = |x: f32| {
        let glow = (1. - (x - shine).abs() / BAND).max(0.);
        Color::lerp(
            Color::lerp(CARD_FROM, CARD_TO, x / 100.),
            Color::WHITE,
            0.22 * glow,
        )
    };
    let mut gradient = LinearGradient::new().angle(135.).stop((at(0.), 0.));
    for x in [shine - BAND, shine, shine + BAND] {
        if x > 0. && x < 100. {
            gradient = gradient.stop((at(x), x));
        }
    }
    gradient.stop((at(100.), 100.))
}

fn action_row() -> Rect {
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .spacing(12.)
        .child(ActionButton {
            text: "Pay",
            icon: lucide::scan_line(),
            route: Route::Send,
        })
        .child(ActionButton {
            text: "Request",
            icon: lucide::arrow_down_left(),
            route: Route::Receive,
        })
}

#[derive(PartialEq)]
struct ActionButton {
    text: &'static str,
    icon: Bytes,
    route: Route,
}

impl Component for ActionButton {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let press = use_press();
        let route = self.route.clone();
        press
            .apply(rect())
            .width(Size::flex(1.))
            .horizontal()
            .center()
            .spacing(8.)
            .padding(16.)
            .corner_radius(16.)
            .background(colors.surface_secondary)
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| {
                let _ = RouterContext::get().replace(route.clone());
            })
            .child(icon(self.icon.clone(), 20., ACCENT))
            .child(label().font_weight(FontWeight::BOLD).text(self.text))
    }
}

#[derive(PartialEq)]
struct TransactionRow {
    tx: HistoryEntry,
}

impl Component for TransactionRow {
    fn render(&self) -> impl IntoElement {
        let settings = use_settings();
        let fiat = use_fiat();
        let wallet = use_wallet();
        let unit = settings.read().unit;
        let colors = palette();
        let tx = &self.tx;
        let txid = tx.txid.clone();

        // What the wallet knows of the order the payment was made in, to show it by.
        let cassis = wallet.cassis();
        let order = tx
            .cassis
            .as_ref()
            .and_then(|c| c.cop_session.as_deref())
            .and_then(|session| {
                #[cfg(test)]
                if let Some(DemoOrders(orders)) = try_consume_context::<DemoOrders>() {
                    return orders.into_iter().find(|o| o.session == session);
                }
                cassis.as_ref()?.order(session)
            });
        // Orders saved before their metadata was kept fall back to what their URI said.
        let known = order
            .as_ref()
            .and_then(|o| cassis.as_ref()?.known_uri(&o.uri));
        let order_name = order
            .as_ref()
            .and_then(|o| o.name.clone())
            .or_else(|| known.as_ref().and_then(|u| u.name.clone()));
        let order_description = order
            .as_ref()
            .and_then(|o| o.description.clone())
            .or_else(|| known.as_ref().and_then(|u| u.description.clone()));
        let order_icon = order
            .as_ref()
            .and_then(|o| o.icon.clone())
            .or_else(|| known.as_ref().and_then(|u| u.icon.clone()));

        let incoming = tx.amount_sat > 0;
        let failed = tx
            .cassis
            .as_ref()
            .is_some_and(|c| !c.refund && c.status == PaymentStatus::Failed);
        // A pre-confirmed Ark payment is already spendable, so it is not shown as pending.
        let pending = (tx.pending && tx.kind != TxKind::Ark)
            || tx
                .cassis
                .as_ref()
                .is_some_and(|c| !c.refund && c.status == PaymentStatus::Pending);
        let likely_failed = tx
            .cassis
            .as_ref()
            .is_some_and(|c| !c.refund && c.likely_failed);
        let mut has_identity = false;
        let (title, badge_icon, badge_color, network) = match (&tx.cassis, tx.kind) {
            (Some(c), _) => {
                let invoice = c.invoice.as_ref().map(|invoice| &invoice.0);
                let invoice_description =
                    invoice.and_then(|invoice| invoice.body.description.clone());
                let payee =
                    invoice.map(|invoice| shorten(&invoice.receiver.payee().to_string(), 8, 8));
                let who = order_name
                    .clone()
                    .or_else(|| c.peer.clone())
                    .or_else(|| c.description.clone())
                    .or(invoice_description)
                    .or(payee);
                has_identity = who.is_some();
                let (title, badge, color) = if c.refund {
                    ("Refund", lucide::undo_2(), POSITIVE)
                } else if failed {
                    ("Payment failed", lucide::x(), NEGATIVE)
                } else if c.direction == Direction::Received {
                    ("Received", lucide::arrow_down_left(), POSITIVE)
                } else {
                    ("Sent", lucide::arrow_up_right(), NEGATIVE)
                };
                // Show who the payment was with when we know, and let the red
                // badge say the rest.
                let title = match who {
                    Some(who) if !c.refund => who,
                    _ => title.to_string(),
                };
                (title, badge, color, "Cassis")
            }
            (None, TxKind::Ark) if incoming => (
                "Received".to_string(),
                lucide::arrow_down_left(),
                POSITIVE,
                "Arkade",
            ),
            (None, TxKind::Ark) => (
                "Sent".to_string(),
                lucide::arrow_up_right(),
                NEGATIVE,
                "Arkade",
            ),
            (None, TxKind::Boarding) => (
                "Deposit".to_string(),
                lucide::arrow_down_left(),
                POSITIVE,
                "On-chain",
            ),
            (None, TxKind::Settlement) => (
                "Settlement".to_string(),
                lucide::refresh_cw(),
                ACCENT,
                "Arkade batch",
            ),
            (None, TxKind::Offboard) => (
                "Withdrawal".to_string(),
                lucide::arrow_up_right(),
                NEGATIVE,
                "On-chain",
            ),
        };
        let amount_color = if failed || pending {
            colors.text_secondary
        } else if incoming {
            POSITIVE
        } else {
            colors.text_primary
        };
        let amount = format_signed_amount(tx.amount_sat, unit);
        let fiat = fiat.text(tx.amount_sat.abs());
        let when = tx.time.map_or("Unconfirmed".to_string(), format_time);
        let subtitle = format!("{when} · {network}");
        let memo = use_memos().read().get(&tx.txid).cloned();
        let payer_note = tx
            .cassis
            .as_ref()
            .and_then(|c| c.payer_note.clone())
            .filter(|note| !note.is_empty());

        rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::flex())
            .cross_align(Alignment::center())
            .spacing(12.)
            .padding((10., 4.))
            .corner_radius(12.)
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| {
                let _ = RouterContext::get().push(Route::Transaction { txid: txid.clone() });
            })
            .child(match order_icon.as_deref() {
                Some(icon) => server_icon(Some(icon), 40.),
                None => {
                    icon_badge(badge_icon, 40., badge_color, badge_color.with_a(36)).into_element()
                }
            })
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(3.)
                    .child(
                        rect()
                            .horizontal()
                            .spacing(6.)
                            .cross_align(Alignment::center())
                            .child(
                                label()
                                    .font_weight(FontWeight::BOLD)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .text(title),
                            )
                            .maybe(pending && !likely_failed, |el| {
                                el.child(pill("Pending", ACCENT))
                            })
                            .maybe(likely_failed, |el| el.child(pill("Likely failed", ACCENT)))
                            .maybe(failed && has_identity, |el| {
                                el.child(pill("Failed", NEGATIVE))
                            }),
                    )
                    .maybe_child(memo.map(|memo| {
                        label()
                            .font_size(13.)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(memo)
                    }))
                    .maybe_child(payer_note.map(|note| {
                        label()
                            .font_size(13.)
                            .color(colors.text_secondary)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(format!("“{note}”"))
                    }))
                    .maybe_child(order_description.map(|description| {
                        label()
                            .font_size(12.)
                            .color(colors.text_secondary)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(description)
                    }))
                    .child(
                        label()
                            .font_size(12.)
                            .color(colors.text_secondary)
                            .text(subtitle),
                    ),
            )
            .child(
                rect()
                    .cross_align(Alignment::end())
                    .spacing(3.)
                    .child(
                        label()
                            .font_weight(FontWeight::BOLD)
                            .color(amount_color)
                            .text(amount),
                    )
                    .child(
                        label()
                            .font_size(12.)
                            .color(colors.text_secondary)
                            .text(fiat),
                    ),
            )
    }
}
