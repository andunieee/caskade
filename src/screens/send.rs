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
        let pending_order = use_pending_order();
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
                    .child(KnownList { pending_order }),
            )
    }
}

/// What is dragged to reorder the known URIs: one of them.
#[derive(Clone, PartialEq)]
struct Dragged(String);

/// The COP URIs to start a new order from. In edit mode they are renamed, hidden and dragged
/// into another order instead of opened.
#[derive(PartialEq)]
struct KnownList {
    pending_order: State<Option<FlowRequest>>,
}

impl Component for KnownList {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let mut editing = use_state(|| false);
        // The URI being renamed, and its name as typed.
        let mut renaming = use_state(|| None::<String>);
        let mut name = use_state(String::new);
        // The store is not state: this redraws the list after it changes.
        let mut changed = use_state(|| 0u32);
        let mut over = use_state(|| None::<String>);
        let dragging = use_drag::<Dragged>().read().is_some();
        let colors = palette();
        let _ = changed();

        let Some(cassis) = wallet.cassis() else {
            return rect().into_element();
        };
        let known = cassis.known_uris();
        if known.is_empty() {
            return rect().into_element();
        }
        let editing_now = editing();

        let rows = known.into_iter().filter_map(|known| {
            let uri = CopUri::parse(&known.uri).ok()?;
            let title = known
                .label
                .clone()
                .or(known.name.clone())
                .or_else(|| uri.name().map(str::to_string))
                .unwrap_or_else(|| shorten(&uri.endpoint, 8, 8));
            let detail = known
                .description
                .clone()
                .unwrap_or_else(|| format_relative(known.last_opened as i64));
            let id = known.uri.clone();
            let is_renaming = renaming.read().as_deref() == Some(id.as_str());
            let text = rect()
                .width(Size::flex(1.))
                .child(label().max_lines(1).text(title.clone()))
                .child(
                    label()
                        .font_size(12.)
                        .color(colors.text_secondary)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(detail),
                );
            let row = rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .padding((10., 0.))
                .spacing(12.)
                .cross_align(Alignment::center())
                .child(server_icon(known.icon.as_deref()));

            if !editing_now {
                let mut pending_order = self.pending_order;
                return Some(
                    row.key(&id)
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| {
                            pending_order.set(Some(FlowRequest {
                                uri: uri.clone(),
                                session: None,
                            }));
                            let _ = RouterContext::get().push(Route::Order);
                        })
                        .child(text)
                        .into_element(),
                );
            }

            let save = {
                let (cassis, id) = (cassis.clone(), id.clone());
                move || {
                    let typed = name.read().trim().to_string();
                    cassis.rename_uri(&id, (!typed.is_empty()).then_some(typed));
                    renaming.set(None);
                    *changed.write() += 1;
                }
            };
            let row = if is_renaming {
                let mut save = save.clone();
                let mut save_again = save.clone();
                row.child(
                    Input::new(name)
                        .width(Size::flex(1.))
                        .placeholder("Name")
                        .on_submit(move |_| save()),
                )
                .child(small_button(lucide::check(), ACCENT, move || save_again()))
            } else {
                let hide = {
                    let (cassis, id) = (cassis.clone(), id.clone());
                    move || {
                        cassis.hide_uri(&id);
                        *changed.write() += 1;
                    }
                };
                let (id_for_rename, title_for_rename) = (id.clone(), title.clone());
                row.child(text)
                    .child(small_button(
                        lucide::pencil(),
                        colors.text_secondary,
                        move || {
                            name.set(title_for_rename.clone());
                            renaming.set(Some(id_for_rename.clone()));
                        },
                    ))
                    .child(small_button(lucide::eye_off(), NEGATIVE, hide))
                    .child(
                        DragZone::new(Dragged(id.clone()))
                            .drag_element(drag_preview(&title))
                            .child(rect().padding(6.).cursor(CursorIcon::Grab).child(icon(
                                lucide::grip_vertical(),
                                18.,
                                colors.text_secondary,
                            ))),
                    )
            };
            let highlighted = dragging && over.read().as_deref() == Some(id.as_str());
            let target = id.clone();
            let cassis = cassis.clone();
            Some(
                DropZone::new(move |Dragged(dragged): Dragged| {
                    cassis.move_uri(&dragged, Some(&target));
                    over.set(None);
                    *changed.write() += 1;
                })
                .on_drag_over({
                    let id = id.clone();
                    move |inside: bool| over.set(inside.then(|| id.clone()))
                })
                .key(&id)
                .width(Size::fill())
                .child(
                    rect()
                        .width(Size::fill())
                        .border(
                            Border::new()
                                .fill(if highlighted {
                                    ACCENT
                                } else {
                                    Color::TRANSPARENT
                                })
                                .width(BorderWidth {
                                    top: 2.,
                                    ..Default::default()
                                })
                                .alignment(BorderAlignment::Inner),
                        )
                        .child(row),
                )
                .into_element(),
            )
        });
        let rows: Vec<Element> = rows.collect();

        let end = (editing_now && dragging).then(|| {
            let cassis = cassis.clone();
            DropZone::new(move |Dragged(dragged): Dragged| {
                cassis.move_uri(&dragged, None);
                *changed.write() += 1;
            })
            .width(Size::fill())
            .child(
                label()
                    .width(Size::fill())
                    .padding((10., 0.))
                    .font_size(12.)
                    .color(colors.text_secondary)
                    .text("Drop here to move it last"),
            )
        });

        rect()
            .width(Size::fill())
            .spacing(8.)
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .cross_align(Alignment::center())
                    .margin((0., 4.))
                    .child(
                        label()
                            .width(Size::flex(1.))
                            .font_size(13.)
                            .font_weight(FontWeight::BOLD)
                            .color(colors.text_secondary)
                            .text("ORDER AGAIN"),
                    )
                    .child(
                        label()
                            .font_size(13.)
                            .color(ACCENT)
                            .cursor(CursorIcon::Pointer)
                            .on_press(move |_| {
                                renaming.set(None);
                                editing.set(!editing_now);
                            })
                            .text(if editing_now { "Done" } else { "Edit" }),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .background(colors.surface_secondary)
                    .corner_radius(16.)
                    .padding((4., 14.))
                    .children(rows)
                    .maybe_child(end),
            )
            .into_element()
    }
}

fn small_button(bytes: Bytes, color: Color, mut on_press: impl FnMut() + 'static) -> Rect {
    rect()
        .padding(6.)
        .corner_radius(99.)
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| on_press())
        .child(icon(bytes, 18., color))
}

/// What follows the pointer while a URI is dragged.
fn drag_preview(title: &str) -> Rect {
    let colors = palette();
    rect()
        .padding((8., 12.))
        .corner_radius(10.)
        .background(colors.surface_primary)
        .shadow(Shadow::new().blur(12.).color(Color::BLACK.with_a(60)))
        .child(label().max_lines(1).text(title.to_string()))
}

/// The icon a server gave itself, if it is written into its metadata: a remote one is never
/// fetched, as a page's images aren't.
fn server_icon(icon: Option<&str>) -> Element {
    use base64::Engine;

    let bytes = icon
        .and_then(|icon| icon.strip_prefix("data:"))
        .and_then(|rest| rest.split_once(','))
        .filter(|(meta, _)| meta.starts_with("image/") && meta.ends_with(";base64"))
        .and_then(|(_, data)| base64::engine::general_purpose::STANDARD.decode(data).ok());
    match (icon, bytes) {
        (Some(icon), Some(bytes)) => rect()
            .width(Size::px(36.))
            .height(Size::px(36.))
            .corner_radius(10.)
            .overflow(Overflow::Clip)
            .child(
                ImageViewer::new((icon.to_string(), Bytes::from(bytes)))
                    .width(Size::px(36.))
                    .height(Size::px(36.)),
            )
            .into_element(),
        _ => icon_badge(lucide::store(), 36., ACCENT, ACCENT.with_a(36)).into_element(),
    }
}
