use freya::{clipboard::Clipboard, icons::lucide, prelude::*, router::RouterContext};

use freya_cop::CopUri;

use crate::{
    app::Route,
    ark::{on_runtime, parse_destination},
    format::{format_relative, shorten},
    scan::{VIEWFINDER, Viewfinder},
    screens::{FlowRequest, flow_for, use_pending_order},
    state::Network,
    ui::*,
    wallet::{Wallet, use_wallet},
};

/// Where a scanned or pasted text leads.
#[derive(Clone, Copy)]
struct Opener {
    wallet: Wallet,
    network: Network,
    error: State<Option<String>>,
    /// Looking up the order a web address publishes.
    resolving: State<bool>,
    pending_order: State<Option<FlowRequest>>,
}

impl Opener {
    /// Opens the payment screen or the order for `raw`, or reports why it can't be paid.
    fn open(mut self, raw: &str) {
        let text = raw.trim().to_string();
        if text.to_ascii_lowercase().starts_with("cop://") {
            match CopUri::parse(&text) {
                Ok(uri) => self.open_order(uri),
                Err(e) => self.error.set(Some(e.to_string())),
            }
            return;
        }
        let message = match parse_destination(&text, self.network.bitcoin()) {
            Ok(destination) => {
                self.error.set(None);
                let _ = RouterContext::get().push(Route::Pay {
                    kind: destination.kind.id().to_string(),
                    address: destination.address,
                    amount: destination.amount_sat.unwrap_or(0),
                });
                return;
            }
            Err(message) => message,
        };
        // A web address may publish an order (`<link rel="cassis-order">`).
        if !text.contains('.') || text.contains(char::is_whitespace) || *self.resolving.peek() {
            self.error.set(Some(message));
            return;
        }
        self.resolving.set(true);
        self.error.set(None);
        spawn(async move {
            let resolved =
                on_runtime(
                    async move { freya_cop::resolve(&text).await.map_err(|e| e.to_string()) },
                )
                .await;
            self.resolving.set(false);
            match resolved {
                Ok(uri) => self.open_order(uri),
                Err(e) => self
                    .error
                    .set(Some(format!("{message}. As a web address: {e}"))),
            }
        });
    }

    /// Opens a new flow to `uri`, or the one it started before if it starts only one.
    fn open_order(mut self, uri: CopUri) {
        self.error.set(None);
        let cassis = self.wallet.peek_cassis();
        self.pending_order.set(Some(flow_for(cassis.as_ref(), uri)));
        let _ = RouterContext::get().push(Route::Order);
    }
}

#[derive(PartialEq)]
pub struct SendScreen;

impl Component for SendScreen {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let manual = use_state(String::new);
        let error = use_state(|| None::<String>);
        let resolving = use_state(|| false);
        let live = use_state(|| false);
        let mut pending_order = use_pending_order();
        let colors = palette();
        let network = Network::CURRENT;
        let has_manual = !manual.read().trim().is_empty();
        let opener = Opener {
            wallet,
            network,
            error,
            resolving,
            pending_order,
        };
        let orders = wallet.cassis().map(|c| c.orders()).unwrap_or_default();
        let recent: Vec<Element> = orders
            .into_iter()
            .take(8)
            .filter_map(|order| {
                let uri = CopUri::parse(&order.uri).ok()?;
                let title = order
                    .name
                    .clone()
                    .unwrap_or_else(|| shorten(&uri.endpoint, 8, 8));
                let session = order.session.clone();
                Some(
                    rect()
                        .key(&order.session)
                        .horizontal()
                        .width(Size::fill())
                        .content(Content::flex())
                        .padding((10., 0.))
                        .spacing(12.)
                        .cross_align(Alignment::center())
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| {
                            pending_order.set(Some(FlowRequest {
                                uri: uri.clone(),
                                session: Some(session.clone()),
                            }));
                            let _ = RouterContext::get().push(Route::Order);
                        })
                        .child(icon_badge(lucide::store(), 36., ACCENT, ACCENT.with_a(36)))
                        .child(
                            rect()
                                .width(Size::flex(1.))
                                .child(label().max_lines(1).text(title))
                                .child(
                                    label()
                                        .font_size(12.)
                                        .color(colors.text_secondary)
                                        .text(format_relative(order.last_opened as i64)),
                                ),
                        )
                        .into_element(),
                )
            })
            .collect();

        #[cfg(target_os = "android")]
        {
            let mut scan = crate::scanner::use_scan_result();
            let mut live = live;
            use_side_effect(move || {
                let scanned = scan.read().clone();
                if let Some(contents) = scanned {
                    scan.set(None);
                    live.set(false);
                    opener.open(&contents);
                }
            });
        }

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Pay", false))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(16.)
                    .cross_align(Alignment::center())
                    .child(Viewfinder {
                        size: VIEWFINDER,
                        live: live(),
                        toggle: Some(live),
                    })
                    .child(label().font_size(13.).color(colors.text_secondary).text(
                        if cfg!(target_os = "android") {
                            "Tap the viewfinder to scan an address or an order."
                        } else {
                            "Scanning is only available on Android. Paste an address instead."
                        },
                    ))
                    .child(
                        Button::new()
                            .cursor(CursorIcon::Pointer)
                            .expanded()
                            .width(Size::fill())
                            .filled()
                            .on_press(move |_| match Clipboard::get() {
                                Ok(text) => opener.open(&text),
                                Err(_) => {
                                    let mut error = error;
                                    error.set(Some("Clipboard is empty".to_string()))
                                }
                            })
                            .child(
                                rect()
                                    .horizontal()
                                    .spacing(8.)
                                    .cross_align(Alignment::center())
                                    .child(icon(lucide::clipboard_paste(), 18., Color::WHITE))
                                    .child("Paste"),
                            ),
                    )
                    .child(
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::flex())
                            .cross_align(Alignment::center())
                            .spacing(10.)
                            .child(rect().width(Size::flex(1.)).child(divider()))
                            .child(
                                label()
                                    .font_size(12.)
                                    .color(colors.text_secondary)
                                    .text("or enter manually"),
                            )
                            .child(rect().width(Size::flex(1.)).child(divider())),
                    )
                    .child(
                        Input::new(manual)
                            .width(Size::fill())
                            .placeholder("Ark or Bitcoin address, cop:// order or web address")
                            .on_submit(move |text: String| opener.open(&text)),
                    )
                    .maybe_child(
                        error
                            .read()
                            .clone()
                            .map(|message| label().color(NEGATIVE).font_size(13.).text(message)),
                    )
                    .child(
                        Button::new()
                            .cursor(CursorIcon::Pointer)
                            .expanded()
                            .width(Size::fill())
                            .outline()
                            .enabled(has_manual && !resolving())
                            .on_press(move |_| opener.open(&manual.read()))
                            .child(if resolving() {
                                "Looking up the order…"
                            } else {
                                "Continue"
                            }),
                    )
                    .maybe(!recent.is_empty(), |el| {
                        el.child(section(
                            "Recent orders",
                            rect().width(Size::fill()).children(recent),
                        ))
                    }),
            )
    }
}
