use freya::{animation::*, clipboard::Clipboard, icons::lucide, prelude::*, router::RouterContext};

use freya_cop::CopUri;

use crate::{
    app::Route,
    ark::{on_runtime, parse_destination},
    format::{format_relative, shorten},
    screens::{FlowRequest, use_pending_order},
    state::Network,
    ui::*,
    wallet::use_wallet,
};

const VIEWFINDER: f32 = 260.;

/// Where a scanned or pasted text leads.
#[derive(Clone, Copy)]
struct Opener {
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

    fn open_order(mut self, uri: CopUri) {
        self.error.set(None);
        self.pending_order
            .set(Some(FlowRequest { uri, session: None }));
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
        let mut pending_order = use_pending_order();
        let colors = palette();
        let network = Network::CURRENT;
        let has_manual = !manual.read().trim().is_empty();
        let opener = Opener {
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
            use_side_effect(move || {
                let scanned = scan.read().clone();
                if let Some(contents) = scanned {
                    scan.set(None);
                    opener.open(&contents);
                }
            });
        }

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Send", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(16.)
                    .cross_align(Alignment::center())
                    .child(Scanner)
                    .child(label().font_size(13.).color(colors.text_secondary).text(
                        if cfg!(target_os = "android") {
                            "Tap the viewfinder and point the camera at an address or an order."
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

#[derive(PartialEq)]
struct Scanner;

impl Component for Scanner {
    fn render(&self) -> impl IntoElement {
        let scan_line = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            conf.on_finish(OnFinish::reverse());
            AnimNum::new(0., 1.)
                .time(1600)
                .ease(Ease::InOut)
                .function(Function::Sine)
        });
        let progress = scan_line.get().value();
        let inner = VIEWFINDER - 48.;

        rect()
            .width(Size::px(VIEWFINDER))
            .height(Size::px(VIEWFINDER))
            .corner_radius(28.)
            .overflow(Overflow::Clip)
            .background(
                RadialGradient::new()
                    .stop(((40, 40, 48), 0.))
                    .stop(((8, 8, 10), 100.)),
            )
            .center()
            .cursor(CursorIcon::Pointer)
            .on_press(|_| {
                #[cfg(target_os = "android")]
                crate::scanner::start();
            })
            .child(icon(
                lucide::qr_code(),
                72.,
                Color::from_af32rgb(0.15, 255, 255, 255),
            ))
            .child(corner(true, true))
            .child(corner(true, false))
            .child(corner(false, true))
            .child(corner(false, false))
            .child(
                rect()
                    .position(
                        Position::new_absolute()
                            .top(24. + progress * inner)
                            .left(24.),
                    )
                    .width(Size::px(inner))
                    .height(Size::px(2.))
                    .background(ACCENT)
                    .shadow(Shadow::new().blur(12.).color(ACCENT)),
            )
    }
}

fn corner(top: bool, left: bool) -> Rect {
    const LEN: f32 = 34.;
    const THICK: f32 = 4.;
    const INSET: f32 = 18.;

    let position = Position::new_absolute();
    let position = if top {
        position.top(INSET)
    } else {
        position.bottom(INSET)
    };
    let position = if left {
        position.left(INSET)
    } else {
        position.right(INSET)
    };

    let bar = |x: f32, y: f32, w: f32, h: f32| {
        rect()
            .position(Position::new_absolute().left(x).top(y))
            .width(Size::px(w))
            .height(Size::px(h))
            .corner_radius(2.)
            .background(ACCENT)
    };

    rect()
        .position(position)
        .width(Size::px(LEN))
        .height(Size::px(LEN))
        .child(bar(0., if top { 0. } else { LEN - THICK }, LEN, THICK))
        .child(bar(if left { 0. } else { LEN - THICK }, 0., THICK, LEN))
}
