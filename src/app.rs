use std::{collections::HashSet, time::Duration};

use freya::{icons::lucide, prelude::*, router::*};

use crate::{
    ark::{HistoryEntry, TxKind},
    cassis::store::PaymentStatus,
    format::format_amount,
    motion::{Appear, use_press},
    screens::*,
    state::Settings,
    ui::{ACCENT, ColorsSheet, Memos, POSITIVE, icon, icon_badge, palette, use_fiat, use_settings},
    wallet::{Status, use_wallet, use_wallet_provider},
};

/// Extra breathing room under the nav tabs. On Android the system bar insets are
/// applied as padding on the root element, so no extra space is needed.
const BOTTOM_INSET: f32 = if cfg!(target_os = "android") { 0. } else { 6. };

/// How long the toast for an incoming payment stays up.
const TOAST_DURATION: Duration = Duration::from_secs(6);
/// Older incoming transactions turning up in the history are not news.
const TOAST_RECENT_SECS: i64 = 600;

/// Window width at which the bottom navigation switches to a sidebar.
const SIDEBAR_BREAKPOINT: f32 = 768.;
const SIDEBAR_WIDTH: f32 = 220.;

pub fn wallet_theme(dark: bool) -> Theme {
    let mut theme = if dark { dark_theme() } else { light_theme() };
    theme.name = if dark { "dark" } else { "light" };
    let colors: Vec<(ColorRole, Color)> = if dark {
        vec![
            (ColorRole::Primary, ACCENT),
            (ColorRole::Secondary, Color::from_rgb(76, 45, 140)),
            (ColorRole::Tertiary, Color::from_rgb(124, 77, 230)),
            (ColorRole::Background, Color::from_rgb(14, 12, 20)),
            (ColorRole::SurfacePrimary, Color::from_rgb(46, 42, 60)),
            (ColorRole::SurfaceSecondary, Color::from_rgb(30, 27, 42)),
            (ColorRole::SurfaceTertiary, Color::from_rgb(22, 19, 31)),
            (ColorRole::Border, Color::from_rgb(46, 42, 60)),
            (ColorRole::TextSecondary, Color::from_rgb(156, 150, 172)),
            (ColorRole::TextHighlight, ACCENT),
        ]
    } else {
        vec![
            (ColorRole::Primary, ACCENT),
            (ColorRole::Secondary, Color::from_rgb(76, 45, 140)),
            (ColorRole::Tertiary, Color::from_rgb(124, 77, 230)),
            (ColorRole::Background, Color::from_rgb(247, 245, 251)),
            (ColorRole::SurfacePrimary, Color::from_rgb(231, 226, 242)),
            (ColorRole::SurfaceSecondary, Color::WHITE),
            (ColorRole::SurfaceTertiary, Color::from_rgb(240, 237, 248)),
            (ColorRole::TextSecondary, Color::from_rgb(110, 103, 130)),
            (ColorRole::TextHighlight, ACCENT),
        ]
    };
    for (role, color) in colors {
        theme.set_var(role.key(), color);
    }
    theme
}

pub fn app() -> impl IntoElement {
    let settings = use_state(Settings::default);
    use_init_theme(move || wallet_theme(settings.peek().dark_mode));
    use_provide_context(move || settings);
    use_side_effect(move || crate::storage::save_settings(&settings.read()));
    let pending_order = use_state(|| None::<FlowRequest>);
    use_provide_context(move || PendingOrder(pending_order));
    let memos = use_state(crate::storage::load_memos);
    use_provide_context(move || Memos(memos));
    use_side_effect(move || crate::storage::save_memos(&memos.read()));
    let wallet = use_wallet_provider();

    if wallet.model.read().status == Status::NoWallet {
        return rect()
            .expanded()
            .theme_background()
            .theme_color()
            .child(OnboardingScreen)
            .into_element();
    }

    Router::<Route>::new(RouterConfig::default).into_element()
}

mod route {
    // The router parses each path segment with `map_err`, and a `String` segment cannot fail, so
    // the closure it writes takes an uninhabited error and the compiler calls the body
    // unreachable. Only scoping the allow over the derive's output silences it.
    #![allow(unreachable_code)]

    use super::*;

    #[derive(Routable, Clone, PartialEq)]
    #[rustfmt::skip]
    pub enum Route {
        #[layout(Shell)]
            #[route("/", HomeScreen)]
            Home,
            #[route("/send", SendScreen)]
            Send,
            #[route("/pay/:kind/:address/:amount", PayScreen)]
            Pay { kind: String, address: String, amount: u64 },
            #[route("/order", OrderScreen)]
            Order,
            #[route("/tx/:txid", TransactionScreen)]
            Transaction { txid: String },
            #[route("/receive", ReceiveScreen)]
            Receive,
            #[route("/activity", ActivityScreen)]
            Activity,
            #[route("/internals", InternalsScreen)]
            Internals,
            #[route("/settings", SettingsScreen)]
            Settings,
    }
}

pub use route::Route;

#[derive(PartialEq)]
struct Shell;

impl Component for Shell {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let insets = crate::insets::use_insets();
        #[cfg(target_os = "android")]
        crate::android::use_text_input();
        let width = Platform::get().current_window().root_size.read().width;
        let wide = width >= SIDEBAR_BREAKPOINT;
        let pan = crate::insets::use_keyboard_pan(insets);
        let wallet = use_wallet();
        let order = use_open_order_provider();
        let route = use_route::<Route>();
        // The order flow stays open while its page or one of its payments shows.
        use_side_effect(move || {
            let route = RouterContext::get().current::<Route>();
            if !matches!(route, Route::Order | Route::Transaction { .. }) {
                order.close(wallet.peek_cassis().as_ref());
            }
        });
        // A `cop://` link the app was opened with opens its order.
        let mut pending_order = use_pending_order();
        use_future(move || async move {
            loop {
                let link = crate::links::next().await;
                let uri = match freya_cop::CopUri::parse(&link) {
                    Ok(uri) => uri,
                    Err(e) => {
                        log::warn!("Not opening {link}: {e}");
                        continue;
                    }
                };
                let router = RouterContext::get();
                if matches!(router.current::<Route>(), Route::Order) {
                    // The order screen opens the pending flow as it mounts: leave it first.
                    let _ = router.replace(Route::Send);
                    async_io::Timer::after(Duration::from_millis(50)).await;
                }
                pending_order.set(Some(flow_for(wallet.peek_cassis().as_ref(), uri)));
                let _ = router.push(Route::Order);
                #[cfg(not(target_os = "android"))]
                Platform::get().focus_window(Platform::window_id());
            }
        });

        // The page keeps its place in the tree in both layouts: moving it would mount it anew
        // when the window crosses the breakpoint, and an open order would be lost.
        let content = rect()
            .width(if wide { Size::flex(1.) } else { Size::fill() })
            .height(if wide { Size::fill() } else { Size::flex(1.) })
            .offset_y(-pan)
            // Each page comes in as it opens.
            .child(
                Appear::new(Outlet::<Route>::new())
                    .expanded()
                    .rise(12.)
                    .duration(240)
                    .key(route.to_string()),
            )
            .child(ArrivalToast);

        rect()
            .native_router()
            .expanded()
            .direction(if wide {
                Direction::Horizontal
            } else {
                Direction::Vertical
            })
            .content(Content::flex())
            .theme_background()
            .theme_color()
            .padding((insets.top, insets.right, insets.bottom, insets.left))
            .child(if wide {
                sidebar(colors.clone())
            } else {
                rect()
            })
            .child(content)
            .child(if wide { rect() } else { bottom_nav(colors) })
    }
}

/// Whether `entry` brought money in, and only just. An invoice waiting to be paid brought
/// nothing yet.
fn arrived(entry: &HistoryEntry, now: i64) -> bool {
    matches!(entry.kind, TxKind::Ark | TxKind::Boarding)
        && entry.amount_sat > 0
        && !awaited(entry)
        && entry.time.is_none_or(|t| now - t < TOAST_RECENT_SECS)
}

/// Whether `entry` is a Cassis invoice not paid, waiting or expired.
fn awaited(entry: &HistoryEntry) -> bool {
    entry
        .cassis
        .as_ref()
        .is_some_and(|c| !c.refund && c.status != PaymentStatus::Done)
}

/// What tells incoming payments apart for the toast. A Cassis payment moves from an entry of its
/// own to the transaction that claims it, so it goes by its payment hash.
fn arrival_key(entry: &HistoryEntry) -> &str {
    match &entry.cassis {
        Some(c) if !c.refund => &c.payment_hash,
        _ => &entry.txid,
    }
}

/// The incoming payments a toast tells about.
#[derive(Clone, PartialEq)]
struct Arrival {
    id: u64,
    entries: Vec<HistoryEntry>,
}

/// A toast for each payment that arrives, whatever screen is open.
#[derive(PartialEq)]
struct ArrivalToast;

impl Component for ArrivalToast {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let unit = use_settings().read().unit;
        let fiat = use_fiat();
        let colors = palette();
        // The incoming transactions seen so far, none until the first snapshot: the ones it
        // has are old news.
        let mut seen = use_state(|| None::<HashSet<String>>);
        let mut shown = use_state(|| None::<Arrival>);
        let mut count = use_state(|| 0u64);

        use_side_effect(move || {
            let Some(snapshot) = wallet.snapshot() else {
                // Connecting again, maybe to another network.
                if seen.peek().is_some() {
                    seen.set(None);
                }
                return;
            };
            let now = jiff::Timestamp::now().as_second();
            // An invoice still waiting is not seen yet, so that its payment shows when it comes.
            let incoming: HashSet<String> = snapshot
                .history
                .iter()
                .filter(|e| e.amount_sat > 0 && !awaited(e))
                .map(|e| arrival_key(e).to_string())
                .collect();
            let fresh: Vec<HistoryEntry> = match &*seen.peek() {
                Some(seen) => snapshot
                    .history
                    .iter()
                    .filter(|e| !seen.contains(arrival_key(e)) && arrived(e, now))
                    .cloned()
                    .collect(),
                None => Vec::new(),
            };
            if seen.peek().as_ref() != Some(&incoming) {
                seen.set(Some(incoming));
            }
            if fresh.is_empty() {
                return;
            }
            let id = *count.peek() + 1;
            count.set(id);
            shown.set(Some(Arrival { id, entries: fresh }));
            spawn(async move {
                async_io::Timer::after(TOAST_DURATION).await;
                if shown.peek().as_ref().is_some_and(|a| a.id == id) {
                    shown.set(None);
                }
            });
        });

        let Some(arrival) = shown.read().clone() else {
            return rect().into_element();
        };
        let total: i64 = arrival.entries.iter().map(|e| e.amount_sat).sum();
        let detail = match arrival.entries.as_slice() {
            [entry] => match (&entry.cassis, entry.kind) {
                (Some(c), _) => c
                    .payer_note
                    .clone()
                    .or_else(|| c.description.clone())
                    .unwrap_or_else(|| "With Cassis".to_string()),
                (None, TxKind::Boarding) if entry.pending => {
                    "Onchain deposit, waiting to confirm".to_string()
                }
                (None, TxKind::Boarding) => "Onchain deposit".to_string(),
                (None, _) => "Offchain payment".to_string(),
            },
            entries => format!("{} payments", entries.len()),
        };
        let single = match arrival.entries.as_slice() {
            [entry] => Some(entry.txid.clone()),
            _ => None,
        };

        rect()
            .layer(Layer::Overlay)
            .position(Position::new_absolute().top(12.).left(16.).right(16.))
            .width(Size::func(|ctx| Some(ctx.parent - 32.)))
            .child(
                Appear::new(
                    rect()
                        .horizontal()
                        .width(Size::fill())
                        .content(Content::flex())
                        .cross_align(Alignment::center())
                        .spacing(12.)
                        .padding((12., 14.))
                        .corner_radius(16.)
                        .background(colors.surface_primary)
                        .shadow((0., 4., 16., 0., Color::BLACK.with_a(60)))
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| {
                            shown.set(None);
                            if let Some(txid) = single.clone() {
                                let _ = RouterContext::get().push(Route::Transaction { txid });
                            }
                        })
                        .child(icon_badge(
                            lucide::arrow_down_left(),
                            36.,
                            POSITIVE,
                            POSITIVE.with_a(40),
                        ))
                        .child(
                            rect()
                                .width(Size::flex(1.))
                                .spacing(2.)
                                .child(label().font_weight(FontWeight::BOLD).text(format!(
                                    "Received {} {}",
                                    format_amount(total, unit),
                                    fiat.approx(total)
                                )))
                                .child(
                                    label()
                                        .font_size(12.)
                                        .color(colors.text_secondary)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis)
                                        .text(detail),
                                ),
                        ),
                )
                .rise(-16.)
                .key(arrival.id),
            )
            .into_element()
    }
}

/// Navigation rail shown on wide windows.
fn sidebar(colors: ColorsSheet) -> Rect {
    rect()
        .width(Size::px(SIDEBAR_WIDTH))
        .height(Size::fill())
        .content(Content::flex())
        .padding((16., 12.))
        .spacing(4.)
        .background(colors.surface_tertiary)
        .border(
            Border::new()
                .fill(colors.border)
                .width(BorderWidth {
                    right: 1.,
                    ..Default::default()
                })
                .alignment(BorderAlignment::Inner),
        )
        .child(
            rect()
                .horizontal()
                .width(Size::fill())
                .padding((4., 8., 16., 8.))
                .spacing(10.)
                .cross_align(Alignment::center())
                .child(icon_badge(lucide::layers(), 34., Color::WHITE, ACCENT))
                .child(
                    label()
                        .font_size(18.)
                        .font_weight(FontWeight::BOLD)
                        .text("Caskade"),
                ),
        )
        .child(NavTab::sidebar(Route::Home, "Wallet", lucide::wallet))
        .child(NavTab::sidebar(Route::Send, "Pay", lucide::scan_line))
        .child(NavTab::sidebar(
            Route::Receive,
            "Request",
            lucide::arrow_down_left,
        ))
        .child(NavTab::sidebar(Route::Internals, "Internals", lucide::cpu))
        .child(NavTab::sidebar(
            Route::Settings,
            "Settings",
            lucide::settings,
        ))
}

/// Tab bar shown on narrow windows, and on Android.
fn bottom_nav(colors: ColorsSheet) -> Rect {
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .padding((8., 8., BOTTOM_INSET, 8.))
        .background(colors.surface_tertiary)
        .border(
            Border::new()
                .fill(colors.border)
                .width(BorderWidth {
                    top: 1.,
                    ..Default::default()
                })
                .alignment(BorderAlignment::Inner),
        )
        .child(NavTab::new(Route::Home, "Wallet", lucide::wallet))
        .child(NavTab::new(Route::Send, "Pay", lucide::scan_line))
        .child(NavTab::new(
            Route::Receive,
            "Request",
            lucide::arrow_down_left,
        ))
        .child(NavTab::new(Route::Internals, "Internals", lucide::cpu))
        .child(NavTab::new(Route::Settings, "Settings", lucide::settings))
}

#[derive(Clone, Copy, PartialEq)]
enum NavStyle {
    Bottom,
    Sidebar,
}

#[derive(PartialEq)]
struct NavTab {
    route: Route,
    label: &'static str,
    icon: Bytes,
    style: NavStyle,
}

impl NavTab {
    fn new(route: Route, label: &'static str, icon: fn() -> Bytes) -> Self {
        Self {
            route,
            label,
            icon: icon(),
            style: NavStyle::Bottom,
        }
    }

    fn sidebar(route: Route, label: &'static str, icon: fn() -> Bytes) -> Self {
        Self {
            route,
            label,
            icon: icon(),
            style: NavStyle::Sidebar,
        }
    }
}

impl Component for NavTab {
    fn render(&self) -> impl IntoElement {
        let current = use_route::<Route>();
        let colors = palette();
        let press = use_press();
        let sidebar = self.style == NavStyle::Sidebar;

        let active = match (&self.route, &current) {
            (Route::Send, Route::Pay { .. } | Route::Order) => true,
            (Route::Home, Route::Activity | Route::Transaction { .. }) => true,
            (a, b) => a == b,
        };
        let color = if active {
            ACCENT
        } else {
            colors.text_secondary
        };
        let route = self.route.clone();

        let tab = press
            .apply(rect())
            .corner_radius(12.)
            .background(if active && sidebar {
                colors.surface_primary
            } else {
                Color::TRANSPARENT
            })
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| {
                if RouterContext::get().current::<Route>() != route {
                    let _ = RouterContext::get().replace(route.clone());
                }
            })
            .child(icon(self.icon.clone(), 22., color))
            .child(
                label()
                    .font_size(if sidebar { 14. } else { 12. })
                    .color(color)
                    .text(self.label),
            );

        if sidebar {
            tab.horizontal()
                .width(Size::fill())
                .padding((10., 12.))
                .spacing(12.)
                .cross_align(Alignment::center())
        } else {
            tab.width(Size::flex(1.))
                .center()
                .spacing(4.)
                .padding((6., 0.))
        }
    }
}
