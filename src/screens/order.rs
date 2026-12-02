use std::{cell::RefCell, pin::pin, rc::Rc, time::Duration};

use freya::{icons::lucide, prelude::*, router::RouterContext};
use freya_cop::{
    CopEvent, CopSession, CopUri, CopView, InvoiceOffer, InvoiceRequest, Mode, SESSION_NOT_FOUND,
};
use futures::future::{Either, select};

use crate::{
    app::Route,
    cassis::{
        Cassis, PaymentNotes, PaymentOffer, RouteOption, Routes, entry_id,
        store::{KnownUri, Order, Snapshot},
    },
    format::*,
    frozen::{self, FrozenPage},
    skin::CaskadeSkin,
    ui::*,
    wallet::{OpKind, OpState, use_wallet},
};

/// An order flow to open: a new one, or an earlier one by its session.
#[derive(Clone, PartialEq)]
pub struct FlowRequest {
    pub uri: CopUri,
    pub session: Option<String>,
}

/// What the order screen shows in place of a flow, for screenshots: a page drawn from a host
/// that never talks to anyone.
#[cfg(test)]
#[derive(Clone)]
pub struct DemoOrder {
    pub name: String,
    pub endpoint: String,
    pub host: freya_hypereffect::SharedHost,
}

/// The flow the order screen opens next, set by whoever navigates there.
#[derive(Clone, Copy)]
pub struct PendingOrder(pub State<Option<FlowRequest>>);

pub fn use_pending_order() -> State<Option<FlowRequest>> {
    use_consume::<PendingOrder>().0
}

/// What the server says of itself in its metadata, which arrives after the flow opens.
#[derive(Clone, PartialEq)]
struct About {
    name: Option<String>,
    description: Option<String>,
    icon: Option<String>,
    single_use: bool,
}

/// Keeps the last screen of a flow, for when its server no longer has it.
struct Saver {
    session: Rc<RefCell<CopSession>>,
    /// The tree saved last.
    saved: Option<hypereffect::Value>,
    /// The flow was not resumed: what it shows is not its last screen.
    stopped: bool,
}

impl Saver {
    fn save(&mut self, cassis: Option<&Cassis>) {
        let (Some(cassis), false) = (cassis, self.stopped) else {
            return;
        };
        let session = self.session.borrow();
        let Some(snapshot) = frozen::take(&*session) else {
            return;
        };
        if self.saved.as_ref() != Some(&snapshot.tree) {
            cassis.save_snapshot(session.session(), &snapshot);
            self.saved = Some(snapshot.tree);
        }
    }
}

/// An invoice the server sent that is not paid yet: the payer can come back to it while the flow
/// is open, until the server sends another.
#[derive(Clone, PartialEq)]
struct Unpaid {
    offer: PaymentOffer,
}

/// An invoice the wallet sent for what the server offers, followed until it is paid.
#[derive(Clone, PartialEq)]
struct Receiving {
    payment_hash: String,
    amount_sat: u64,
    expires_at: u64,
    status: ReceivingStatus,
}

#[derive(Clone, Copy, PartialEq)]
enum ReceivingStatus {
    Waiting,
    Paid,
    Expired,
}

/// What the wallet asks the payer, over the page.
#[derive(Clone, PartialEq)]
enum Sheet {
    Pay {
        offer: PaymentOffer,
    },
    /// The server offers money.
    Receive {
        request: InvoiceRequest,
    },
    Message(Result<String, String>),
}

/// The order flow open now, with what the wallet shows over its page. The app holds it so the
/// flow stays open while a payment made in it is looked at.
#[derive(Clone, Copy)]
pub struct OpenOrder {
    flow: State<Option<Flow>>,
    sheet: State<Option<Sheet>>,
    unpaid: State<Option<Unpaid>>,
    receiving: State<Option<Receiving>>,
    about: State<Option<About>>,
    /// The server no longer has the flow: its last screen, as the wallet saw it.
    lost: State<Option<Snapshot>>,
}

#[derive(Clone)]
struct Flow {
    session: Rc<RefCell<CopSession>>,
    saver: Rc<RefCell<Saver>>,
}

impl OpenOrder {
    /// Opens the flow of `request` in place of the one held, unless it is that one.
    fn open(mut self, request: FlowRequest, cassis: Option<&Cassis>) {
        let held = self
            .flow
            .peek()
            .as_ref()
            .map(|f| f.session.borrow().session().to_string());
        if request.session.is_some() && request.session == held {
            return;
        }
        self.close(cassis);
        // Back in a flow, the invoice it still waits to be paid.
        let receiving = request
            .session
            .as_deref()
            .zip(cassis)
            .and_then(|(session, cassis)| cassis.awaited_in(session))
            .map(|payment| Receiving {
                payment_hash: payment.payment_hash,
                amount_sat: payment.amount_sat,
                expires_at: payment.expires_at,
                status: ReceivingStatus::Waiting,
            });
        let endpoint: freya_cop::EndpointFuture = match cassis {
            Some(cassis) => cassis.peer_endpoint(&request.uri.endpoint),
            // Never from an ephemeral key: without the node there is no key to talk from.
            None => Box::pin(async { Err("this wallet is not on Cassis yet".to_string()) }),
        };
        let session = CopSession::open_from(
            &crate::ark::runtime(),
            request.uri,
            request.session,
            endpoint,
        );
        if let Some(cassis) = cassis {
            remember(cassis, &session, None);
        }
        let session = Rc::new(RefCell::new(session));
        let saver = Rc::new(RefCell::new(Saver {
            session: session.clone(),
            saved: None,
            stopped: false,
        }));
        self.receiving.set(receiving);
        self.flow.set(Some(Flow { session, saver }));
    }

    /// Ends the flow held, if there is one.
    pub fn close(mut self, cassis: Option<&Cassis>) {
        if self.flow.peek().is_none() {
            return;
        }
        if let Some(flow) = self.flow.write().take() {
            flow.saver.borrow_mut().save(cassis);
        }
        self.sheet.set(None);
        self.unpaid.set(None);
        self.receiving.set(None);
        self.about.set(None);
        self.lost.set(None);
    }
}

/// Holds the open order flow for the screens below.
pub fn use_open_order_provider() -> OpenOrder {
    let order = OpenOrder {
        flow: use_state(|| None),
        sheet: use_state(|| None),
        unpaid: use_state(|| None),
        receiving: use_state(|| None),
        about: use_state(|| None),
        lost: use_state(|| None),
    };
    use_provide_context(move || order);
    order
}

/// An order flow: the server's page, and the wallet's own screens for what it asks to be paid.
#[derive(PartialEq)]
pub struct OrderScreen;

impl Component for OrderScreen {
    fn render(&self) -> impl IntoElement {
        #[cfg(test)]
        if let Some(demo) = try_consume_context::<DemoOrder>() {
            let rev = use_state(|| 0u64);
            let skin = use_hook(CaskadeSkin::shared);
            let page = freya_hypereffect::HyperView::new(demo.host, rev).skin(skin);
            return rect()
                .expanded()
                .child(order_page(
                    Some(demo.name),
                    &demo.endpoint,
                    false,
                    page.into_element(),
                ))
                .into_element();
        }
        let wallet = use_wallet();
        let mut pending = use_pending_order();
        let order = use_consume::<OpenOrder>();
        let OpenOrder {
            sheet,
            unpaid,
            mut receiving,
            mut about,
            lost,
            ..
        } = order;
        let skin = use_hook(CaskadeSkin::shared);

        // The app holds the flow, which outlives this screen: the shell ends it once neither its
        // page nor one of its payments shows.
        let flow = use_hook(move || {
            if let Some(request) = pending.write().take() {
                order.open(request, wallet.peek_cassis().as_ref());
            }
            order.flow.peek().clone()
        });
        let (session, saver) = flow.map(|f| (f.session, f.saver)).unzip();
        use_drop({
            let saver = saver.clone();
            move || {
                if let Some(saver) = saver {
                    saver.borrow_mut().save(wallet.peek_cassis().as_ref());
                }
            }
        });

        // The server's name and mode come with its metadata, after the page has started: keep
        // what the flow and its URI are remembered by up to date with them, and the last screen
        // saved.
        use_future({
            let (session, saver) = (session.clone(), saver.clone());
            move || {
                let (session, saver) = (session.clone(), saver.clone());
                async move {
                    let (Some(session), Some(saver)) = (session, saver) else {
                        return;
                    };
                    loop {
                        let now = {
                            let mut s = session.borrow_mut();
                            s.metadata().map(|m| About {
                                name: m.name,
                                description: m.description,
                                icon: m.icon,
                                single_use: s.mode() == Mode::SingleUse,
                            })
                        };
                        let cassis = wallet.peek_cassis();
                        if let Some(now) = now
                            && about.peek().as_ref() != Some(&now)
                        {
                            if let Some(cassis) = &cassis {
                                remember(cassis, &session.borrow(), Some(&now));
                                learn(cassis, &session.borrow(), &now);
                            }
                            about.set(Some(now));
                        }
                        saver.borrow_mut().save(cassis.as_ref());
                        async_io::Timer::after(Duration::from_millis(500)).await;
                    }
                }
            }
        });
        // The invoice the wallet sent is paid once the node has claimed the payment, which the
        // store is told of. Reading the invoice here starts the wait over for each one sent.
        use_future(move || {
            let waiting = receiving
                .read()
                .clone()
                .filter(|r| r.status == ReceivingStatus::Waiting);
            async move {
                let (Some(r), Some(cassis)) = (waiting, wallet.peek_cassis()) else {
                    return;
                };
                let mut changes = cassis.watch_payments();
                let left = r
                    .expires_at
                    .saturating_sub(jiff::Timestamp::now().as_second() as u64);
                let mut expired = async_io::Timer::after(Duration::from_secs(left));
                let status = loop {
                    if cassis.is_settled(&r.payment_hash) {
                        break ReceivingStatus::Paid;
                    }
                    match select(pin!(changes.changed()), &mut expired).await {
                        Either::Left((Ok(()), _)) => {}
                        Either::Left((Err(_), _)) => return,
                        Either::Right(_) => break ReceivingStatus::Expired,
                    }
                };
                if let Some(now) = receiving
                    .write()
                    .as_mut()
                    .filter(|now| now.payment_hash == r.payment_hash)
                {
                    now.status = status;
                }
                if status == ReceivingStatus::Paid {
                    wallet.refresh().await;
                }
            }
        });
        let (Some(session), Some(saver)) = (session, saver) else {
            return rect()
                .expanded()
                .child(page_header("Order", true))
                .child(
                    rect()
                        .padding(16.)
                        .child(banner("There is no order to open.", NEGATIVE)),
                )
                .into_element();
        };

        let on_event = {
            let session = session.clone();
            move |event: CopEvent| {
                let cassis = wallet.peek_cassis();
                if let Some(cassis) = &cassis {
                    remember(cassis, &session.borrow(), about.peek().as_ref());
                }
                let mut saver = saver.borrow_mut();
                if event.close_reason() == Some(SESSION_NOT_FOUND) {
                    saver.stopped = true;
                    let snapshot = cassis
                        .as_ref()
                        .and_then(|c| c.snapshot(session.borrow().session()));
                    if let Some(snapshot) = snapshot {
                        let (mut lost, mut unpaid) = (lost, unpaid);
                        unpaid.set(None);
                        lost.set(Some(snapshot));
                        return;
                    }
                } else if matches!(event, CopEvent::Closed(_)) {
                    saver.save(cassis.as_ref());
                }
                drop(saver);
                handle_event(cassis, sheet, unpaid, event);
            }
        };

        let (name, endpoint, via_relay) = {
            let s = session.borrow();
            let name = about
                .read()
                .as_ref()
                .and_then(|a| a.name.clone())
                .or_else(|| s.uri().name().map(str::to_string));
            (name, s.uri().endpoint.clone(), s.uri().relay.is_some())
        };
        let page = match lost.read().clone() {
            Some(snapshot) => rect()
                .width(Size::fill())
                .spacing(14.)
                .child(banner(
                    format!(
                        "They don't have your order anymore. This was the last screen you saw in \
                         it, {}.",
                        format_relative(snapshot.taken_at as i64)
                    ),
                    NEGATIVE,
                ))
                .child(FrozenPage {
                    snapshot,
                    skin: skin.clone(),
                })
                .into_element(),
            None => CopView::new(session.clone(), on_event)
                .skin(skin)
                .into_element(),
        };

        rect()
            .expanded()
            .child(order_page(name.clone(), &endpoint, via_relay, page))
            .maybe_child(sheet.read().is_none().then(|| {
                rect()
                    .layer(Layer::Overlay)
                    .position(Position::new_absolute().bottom(16.).left(16.).right(16.))
                    .width(Size::func(|ctx| Some(ctx.parent - 32.)))
                    .spacing(8.)
                    .maybe_child(receiving.read().clone().map(|r| ReceivingBar {
                        receiving: r,
                        dismiss: receiving,
                    }))
                    .maybe_child(unpaid.read().clone().map(|u| UnpaidBar {
                        unpaid: u,
                        sheet,
                        dismiss: unpaid,
                    }))
            }))
            .maybe_child(sheet.read().clone().map(|s| {
                SheetView {
                    sheet: s,
                    state: sheet,
                    unpaid,
                    receiving,
                    session: session.clone(),
                    peer: name,
                }
                .into_element()
            }))
            .into_element()
    }
}

/// The page of an order: who it is with, and what their server shows.
fn order_page(name: Option<String>, endpoint: &str, via_relay: bool, page: Element) -> ScrollView {
    let colors = palette();
    ScrollView::new()
        .width(Size::fill())
        .height(Size::fill())
        .child(page_header(
            name.unwrap_or_else(|| "Order".to_string()),
            true,
        ))
        .child(
            rect()
                .width(Size::fill())
                .padding((0., 16., 24., 16.))
                .spacing(14.)
                .child(
                    // What identifies a server is its key, not what it calls itself.
                    rect()
                        .horizontal()
                        .width(Size::fill())
                        .spacing(8.)
                        .cross_align(Alignment::center())
                        .child(icon(lucide::shield_check(), 16., colors.text_secondary))
                        .child(
                            label()
                                .font_size(12.)
                                .color(colors.text_secondary)
                                .max_lines(1)
                                .text(format!(
                                    "Server {}{}",
                                    shorten(endpoint, 8, 8),
                                    if via_relay { " · custom relay" } else { "" }
                                )),
                        ),
                )
                .child(page),
        )
}

/// Keep the flow in the list of orders, so it can be reopened with the same session. Until the
/// server has said what it is (`about`), what was known of it before, or what its URI said, is
/// kept.
fn remember(cassis: &Cassis, session: &CopSession, about: Option<&About>) {
    let known = cassis.order(session.session());
    let uri = session.uri().to_string();
    let known_uri = cassis.known_uri(&uri);
    let name = about
        .and_then(|a| a.name.clone())
        .or_else(|| known.as_ref().and_then(|o| o.name.clone()))
        .or_else(|| known_uri.as_ref().and_then(|u| u.name.clone()))
        .or_else(|| session.uri().name().map(str::to_string));
    let description = about
        .and_then(|a| a.description.clone())
        .or_else(|| known.as_ref().and_then(|o| o.description.clone()))
        .or_else(|| known_uri.as_ref().and_then(|u| u.description.clone()));
    let icon = about
        .and_then(|a| a.icon.clone())
        .or_else(|| known.as_ref().and_then(|o| o.icon.clone()))
        .or_else(|| known_uri.as_ref().and_then(|u| u.icon.clone()));
    let single_use = match about {
        Some(about) => about.single_use,
        None => known.is_some_and(|o| o.single_use),
    };
    cassis.remember_order(Order {
        session: session.session().to_string(),
        uri,
        name,
        description,
        icon,
        last_opened: jiff::Timestamp::now().as_second() as u64,
        single_use,
    });
}

/// Keep the URI a flow was started from, to start new ones from, unless its server says it starts
/// one flow only.
fn learn(cassis: &Cassis, session: &CopSession, about: &About) {
    let uri = session.uri().to_string();
    if about.single_use {
        cassis.forget_uri(&uri);
        return;
    }
    cassis.learn_uri(KnownUri {
        uri,
        label: None,
        hidden: false,
        name: about.name.clone(),
        description: about.description.clone(),
        icon: about.icon.clone(),
        last_opened: jiff::Timestamp::now().as_second() as u64,
    });
}

/// The order flow a scanned `uri` opens: the one it started before if the server said it starts
/// only one, else a new one.
pub fn flow_for(cassis: Option<&Cassis>, uri: CopUri) -> FlowRequest {
    let session = cassis.and_then(|cassis| {
        cassis
            .orders()
            .into_iter()
            .find(|o| o.single_use && CopUri::parse(&o.uri).is_ok_and(|u| u == uri))
            .map(|o| o.session)
    });
    FlowRequest { uri, session }
}

fn handle_event(
    cassis: Option<Cassis>,
    mut sheet: State<Option<Sheet>>,
    mut unpaid: State<Option<Unpaid>>,
    event: CopEvent,
) {
    if event.close_reason() == Some(SESSION_NOT_FOUND) {
        unpaid.set(None);
        sheet.set(Some(Sheet::Message(Err(
            "The server no longer has this order. Any payments made in it are still in your history."
                .to_string(),
        ))));
        return;
    }
    let Some(cassis) = cassis else {
        if !matches!(event, CopEvent::Closed(_)) {
            sheet.set(Some(Sheet::Message(Err(
                "This wallet is not on Cassis yet, see Settings.".to_string(),
            ))));
        }
        return;
    };
    match event {
        // A new invoice replaces the one that was waiting.
        CopEvent::Invoice(InvoiceOffer { invoice }) => match cassis.offer(invoice) {
            Ok(offer) => {
                unpaid.set(Some(Unpaid {
                    offer: offer.clone(),
                }));
                sheet.set(Some(Sheet::Pay { offer }));
            }
            Err(e) => sheet.set(Some(Sheet::Message(Err(e)))),
        },
        CopEvent::InvoiceRequest(request) => sheet.set(Some(Sheet::Receive { request })),
        CopEvent::Closed(_) => {}
    }
}

/// Dims the whole window behind `content`, which keeps clear of the system bars.
fn overlay(insets: crate::insets::Insets, content: impl Into<Element>) -> Rect {
    rect()
        .layer(Layer::Overlay)
        .position(Position::new_global().top(0.).left(0.))
        .width(Size::window_percent(100.))
        .height(Size::window_percent(100.))
        .center()
        .padding((
            insets.top + 16.,
            insets.right + 16.,
            insets.bottom + 16.,
            insets.left + 16.,
        ))
        .background(Color::BLACK.with_a(170))
        .child(content)
}

/// A bar over the bottom of the page, for what the order is waiting on.
fn bar(colors: &ColorsSheet) -> Rect {
    rect()
        .width(Size::fill())
        .horizontal()
        .content(Content::flex())
        .cross_align(Alignment::center())
        .padding((12., 16.))
        .spacing(12.)
        .corner_radius(16.)
        .background(colors.surface_primary)
        .shadow(Shadow::new().blur(16.).color(Color::BLACK.with_a(60)))
}

fn dismiss_button(colors: &ColorsSheet, mut dismiss: impl FnMut() + 'static) -> Rect {
    rect()
        .padding(6.)
        .corner_radius(99.)
        .background(colors.surface_secondary)
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| dismiss())
        .child(icon(lucide::x(), 18., colors.text_primary))
}

/// The invoice the wallet sent for what the server offers: whether it is paid yet, and the way
/// to its payment.
#[derive(PartialEq)]
struct ReceivingBar {
    receiving: Receiving,
    dismiss: State<Option<Receiving>>,
}

impl Component for ReceivingBar {
    fn render(&self) -> impl IntoElement {
        let unit = use_settings().read().unit;
        let colors = palette();
        let mut dismiss = self.dismiss;
        let Receiving {
            payment_hash,
            amount_sat,
            status,
            ..
        } = self.receiving.clone();
        let amount = format_amount(amount_sat as i64, unit);
        let (glyph, color, text) = match status {
            ReceivingStatus::Waiting => (lucide::loader(), ACCENT, format!("Waiting for {amount}")),
            ReceivingStatus::Paid => (
                lucide::circle_check(),
                POSITIVE,
                format!("{amount} received"),
            ),
            ReceivingStatus::Expired => (
                lucide::circle_alert(),
                NEGATIVE,
                format!("Invoice for {amount} expired"),
            ),
        };
        bar(&colors)
            .child(icon(glyph, 20., color))
            .child(
                label()
                    .width(Size::flex(1.))
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .text(text),
            )
            .child(
                Button::new()
                    .cursor(CursorIcon::Pointer)
                    .filled()
                    .on_press(move |_| {
                        let _ = RouterContext::get().push(Route::Transaction {
                            txid: entry_id(&payment_hash),
                        });
                    })
                    .child("View"),
            )
            .child(dismiss_button(&colors, move || dismiss.set(None)))
    }
}

/// The invoice the payer put off, to pay it after all.
#[derive(PartialEq)]
struct UnpaidBar {
    unpaid: Unpaid,
    sheet: State<Option<Sheet>>,
    dismiss: State<Option<Unpaid>>,
}

impl Component for UnpaidBar {
    fn render(&self) -> impl IntoElement {
        let unit = use_settings().read().unit;
        let colors = palette();
        let mut sheet = self.sheet;
        let mut dismiss = self.dismiss;
        let Unpaid { offer } = self.unpaid.clone();
        bar(&colors)
            .child(icon(lucide::receipt(), 20., ACCENT))
            .child(
                label()
                    .width(Size::flex(1.))
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .text(format!(
                        "Invoice for {} waiting",
                        format_amount(offer.amount_sat as i64, unit)
                    )),
            )
            .child(
                Button::new()
                    .cursor(CursorIcon::Pointer)
                    .filled()
                    .on_press(move |_| {
                        sheet.set(Some(Sheet::Pay {
                            offer: offer.clone(),
                        }))
                    })
                    .child("Pay"),
            )
            .child(dismiss_button(&colors, move || dismiss.set(None)))
    }
}

fn wide_button(text: impl Into<String>) -> Button {
    Button::new()
        .cursor(CursorIcon::Pointer)
        .expanded()
        .width(Size::fill())
        .child(text.into())
}

/// Actions laid out two to a line: a pair shares the line, and a third goes below them.
fn action_rows(actions: Vec<Element>) -> Rect {
    rect()
        .width(Size::fill())
        .spacing(8.)
        .children(actions.chunks(2).map(|row| {
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .spacing(8.)
                .children(
                    row.iter()
                        .cloned()
                        .map(|action| rect().width(Size::flex(1.)).child(action).into_element()),
                )
        }))
}

struct SheetView {
    sheet: Sheet,
    state: State<Option<Sheet>>,
    unpaid: State<Option<Unpaid>>,
    receiving: State<Option<Receiving>>,
    session: Rc<RefCell<CopSession>>,
    peer: Option<String>,
}

impl PartialEq for SheetView {
    fn eq(&self, other: &Self) -> bool {
        self.sheet == other.sheet
            && self.state == other.state
            && self.unpaid == other.unpaid
            && self.receiving == other.receiving
            && Rc::ptr_eq(&self.session, &other.session)
            && self.peer == other.peer
    }
}

impl Component for SheetView {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let insets = crate::insets::use_insets();
        let mut state = self.state;

        let content = match &self.sheet {
            Sheet::Pay { offer } => PayCard {
                offer: offer.clone(),
                state,
                unpaid: self.unpaid,
                peer: self.peer.clone(),
                cop_session: self.session.borrow().session().to_string(),
            }
            .into_element(),
            Sheet::Receive { request } => ReceiveCard {
                request: request.clone(),
                state,
                receiving: self.receiving,
                session: self.session.clone(),
                peer: self.peer.clone(),
            }
            .into_element(),
            Sheet::Message(result) => {
                let (text, color) = match result {
                    Ok(t) => (t.clone(), POSITIVE),
                    Err(e) => (e.clone(), NEGATIVE),
                };
                rect()
                    .width(Size::fill())
                    .spacing(14.)
                    .child(banner(text, color))
                    .child(
                        wide_button("Close")
                            .outline()
                            .on_press(move |_| state.set(None)),
                    )
                    .into_element()
            }
        };

        // The card is never taller than the window: what does not fit scrolls.
        let room = (insets.top + insets.bottom + 32.).ceil() as i32;
        overlay(
            insets,
            rect()
                .width(Size::fill())
                .max_width(Size::px(640.))
                .corner_radius(20.)
                .overflow(Overflow::Clip)
                .background(colors.surface_secondary)
                .child(
                    ScrollView::new()
                        .width(Size::fill())
                        .height(Size::auto())
                        .max_height(Size::func_data(
                            move |ctx| Some(ctx.root - room as f32),
                            &room,
                        ))
                        .child(
                            rect()
                                .width(Size::fill())
                                .padding(20.)
                                .spacing(14.)
                                .child(content),
                        ),
                ),
        )
    }
}

/// The wallet's payment screen: amount and payee from the invoice, never from the page.
#[derive(PartialEq)]
struct PayCard {
    offer: PaymentOffer,
    state: State<Option<Sheet>>,
    unpaid: State<Option<Unpaid>>,
    peer: Option<String>,
    cop_session: String,
}

impl Component for PayCard {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let settings = use_settings();
        let fiat = use_fiat();
        let colors = palette();
        let unit = settings.read().unit;
        let mut my_op = use_state(|| None::<u64>);
        let mut start_error = use_state(|| None::<String>);
        let mut state = self.state;
        let mut unpaid = self.unpaid;
        let offer = self.offer.clone();

        // The ways to pay the invoice, the ones found so far, and the one to pay over: the direct
        // one, when there is one, until it fails and the others are offered.
        let routes = use_state({
            let offer = offer.clone();
            move || {
                let relays = settings.peek().relays.clone();
                wallet.peek_cassis().map(|c| c.routes(&offer, relays))
            }
        });
        let mut options = use_state(Vec::<RouteOption>::new);
        let mut chosen = use_state(|| None::<RouteOption>);
        // The routes attempts went over.
        let mut tried = use_state(Vec::<RouteOption>::new);
        let mut show_invoice = use_state(|| false);
        use_future({
            let offer = offer.clone();
            move || {
                let offer = offer.clone();
                async move {
                    let (Some(cassis), Some(routes)) =
                        (wallet.peek_cassis(), routes.peek().clone())
                    else {
                        return;
                    };
                    if offer.direct
                        && let Ok(direct) = cassis.more_routes(&routes, &offer, 1).await
                    {
                        chosen.set(direct.first().cloned());
                        options.set(direct);
                    }
                }
            }
        });

        let op = wallet.operation().filter(|op| Some(op.id) == my_op());
        let running = op.as_ref().is_some_and(|op| op.state == OpState::Running);
        let failed = matches!(op.as_ref().map(|op| &op.state), Some(OpState::Failed(_)));
        // An attempt that locked coins cannot be followed by another: the payee could still claim
        // the first one.
        let locked = failed
            && wallet
                .cassis()
                .and_then(|cassis| cassis.payment_entry(&offer.payment_hash())?.cassis)
                .is_some_and(|c| c.txid.is_some());
        let spendable = wallet.snapshot().map(|s| s.spendable_sat()).unwrap_or(0);
        let enough = spendable >= offer.amount_sat;
        let amount = format_amount(offer.amount_sat as i64, unit);

        // The sheet can be closed while it pays: the payment goes on at the app root, and the
        // wallet shows how it went. The invoice is not waiting anymore, so its bar goes too.
        let close = move |_| {
            if let Some(id) = my_op() {
                wallet.dismiss_operation(id);
            }
            if running {
                unpaid.set(None);
            }
            state.set(None);
        };
        // Drops the invoice too, so the bar to pay it later does not show.
        let cancel = move |_| {
            if let Some(id) = my_op() {
                wallet.dismiss_operation(id);
            }
            unpaid.set(None);
            state.set(None);
        };

        if let Some(OpState::Done(_)) = op.as_ref().map(|op| &op.state) {
            if unpaid.peek().as_ref().is_some_and(|u| u.offer == offer) {
                unpaid.set(None);
            }
            return rect()
                .width(Size::fill())
                .spacing(14.)
                .cross_align(Alignment::center())
                .child(icon_badge(
                    lucide::check(),
                    72.,
                    POSITIVE,
                    POSITIVE.with_a(40),
                ))
                .child(
                    label()
                        .font_size(22.)
                        .font_weight(FontWeight::BOLD)
                        .text("Payment sent"),
                )
                .child(label().color(colors.text_secondary).text(amount))
                .child(PaymentRoute {
                    payment_hash: offer.payment_hash(),
                })
                .child(wide_button("Done").filled().on_press(close))
                .into_element();
        }

        let pay = {
            let offer = offer.clone();
            let notes = PaymentNotes {
                peer: self.peer.clone(),
                cop_session: Some(self.cop_session.clone()),
            };
            move |_| {
                let (Some(cassis), Some(routes)) = (wallet.cassis(), routes.peek().clone()) else {
                    start_error.set(Some("This wallet is not on Cassis.".to_string()));
                    return;
                };
                let (offer, notes) = (offer.clone(), notes.clone());
                let route = chosen.peek().clone();
                let attempt = route.clone();
                match wallet.run(OpKind::Cassis, move |_| async move {
                    cassis.pay(&offer, notes, &routes, route).await
                }) {
                    Some(id) => {
                        start_error.set(None);
                        my_op.set(Some(id));
                        tried.write().extend(attempt);
                    }
                    None => start_error.set(Some(
                        "Another wallet operation is running. Wait for it to finish.".to_string(),
                    )),
                }
            }
        };
        // The state of the payment, large enough to see before the amount.
        let status = match op.as_ref().map(|op| &op.state) {
            Some(OpState::Running) => Some(status_hero(
                lucide::loader(),
                ACCENT,
                "Payment pending",
                Some("You can close this—the payment will finish in the background.".to_string()),
            )),
            Some(OpState::Failed(error)) => Some(status_hero(
                lucide::circle_alert(),
                NEGATIVE,
                "Payment failed",
                Some(error.clone()),
            )),
            _ => None,
        };

        rect()
            .width(Size::fill())
            .spacing(14.)
            .maybe_child(status)
            .maybe_child(failed.then(|| PaymentRoute {
                payment_hash: offer.payment_hash(),
            }))
            .maybe_child(
                (failed && !locked && offer.routed)
                    .then(|| routes.read().clone())
                    .flatten()
                    .map(|routes| RouteChoice {
                        offer: offer.clone(),
                        routes,
                        options,
                        chosen,
                        tried,
                        retry: true,
                    }),
            )
            .child(
                label()
                    .font_size(13.)
                    .color(colors.text_secondary)
                    .text("Payment request"),
            )
            .child(
                rect()
                    .spacing(2.)
                    .child(
                        label()
                            .font_size(34.)
                            .font_weight(FontWeight::BOLD)
                            .text(amount),
                    )
                    .child(
                        label()
                            .font_size(13.)
                            .color(colors.text_secondary)
                            .text(fiat.text(offer.amount_sat as i64)),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .child(kv_row("To", shorten(&offer.payee, 8, 8)))
                    .maybe_child(offer.description.clone().map(|d| kv_row("Description", d)))
                    .maybe_child(
                        chosen
                            .read()
                            .as_ref()
                            .is_some_and(|c| c.hops.is_empty())
                            .then(|| kv_row("Route", "Direct, within Arkade")),
                    )
                    .child(kv_row("Expires", format_time(offer.expires_at as i64))),
            )
            .child(
                wide_button(if show_invoice() {
                    "Hide invoice details"
                } else {
                    "Show invoice details"
                })
                .flat()
                .on_press(move |_| show_invoice.toggle()),
            )
            .maybe_child(show_invoice().then(|| invoice_details(&offer)))
            .maybe_child(
                (!offer.direct && !failed && !running)
                    .then(|| routes.read().clone())
                    .flatten()
                    .map(|routes| RouteChoice {
                        offer: offer.clone(),
                        routes,
                        options,
                        chosen,
                        tried,
                        retry: false,
                    }),
            )
            .maybe_child((!enough && !running).then(|| {
                banner(
                    format!(
                        "Not enough funds: {} spendable.",
                        format_amount(spendable as i64, unit)
                    ),
                    NEGATIVE,
                )
            }))
            .maybe_child(start_error.read().clone().map(|e| banner(e, NEGATIVE)))
            .child(action_rows({
                let mut actions = vec![
                    wide_button(if running {
                        "Paying…"
                    } else if failed {
                        "Retry"
                    } else {
                        "Pay"
                    })
                    .filled()
                    // With no route to pay over there is nothing to pay or retry.
                    .enabled(
                        enough && !running && !locked && !wallet.busy() && chosen.read().is_some(),
                    )
                    .on_press(pay)
                    .into_element(),
                    wide_button(if running { "Close" } else { "Not now" })
                        .flat()
                        .on_press(close)
                        .into_element(),
                ];
                // A payment under way cannot be canceled anymore, so there is nothing to cancel.
                if !running {
                    actions.push(wide_button("Cancel").flat().on_press(cancel).into_element());
                }
                actions
            }))
            .into_element()
    }
}

/// Everything the invoice says, and the invoice itself, to check or copy.
fn invoice_details(offer: &PaymentOffer) -> Rect {
    let mut details = rect().width(Size::fill());
    for (name, value) in offer.fields() {
        details = details.child(copyable_row(name, &value));
    }
    details.child(copyable_row("Invoice", &offer.json()))
}

/// Routes the choice offers besides the direct one.
const ROUTES_OFFERED: usize = 3;

/// The routes an invoice can be paid over, to pick one from; after a failed attempt, the ones
/// around the hops it failed at, with more found for the ones gone. The best route not tried yet
/// is picked to start with.
#[derive(PartialEq)]
struct RouteChoice {
    offer: PaymentOffer,
    routes: Routes,
    /// The routes found so far, best first.
    options: State<Vec<RouteOption>>,
    chosen: State<Option<RouteOption>>,
    tried: State<Vec<RouteOption>>,
    /// An earlier attempt failed.
    retry: bool,
}

impl Component for RouteChoice {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let settings = use_settings();
        let unit = settings.read().unit;
        let colors = palette();
        let (mut options, mut chosen, tried) = (self.options, self.chosen, self.tried);
        let mut searching = use_state(|| true);
        let mut error = use_state(|| None::<String>);
        let (offer, routes) = (self.offer.clone(), self.routes.clone());
        use_future(move || {
            let (offer, routes) = (offer.clone(), routes.clone());
            async move {
                let Some(cassis) = wallet.peek_cassis() else {
                    return;
                };
                // Routes over a hop an attempt just failed at are gone.
                let mut found = cassis.around_failed_hops(&offer, options.peek().clone());
                let routed = found.iter().filter(|o| !o.hops.is_empty()).count();
                if routed < ROUTES_OFFERED {
                    match cassis
                        .more_routes(&routes, &offer, ROUTES_OFFERED - routed)
                        .await
                    {
                        Ok(more) => found.extend(more),
                        Err(e) => error.set(Some(e)),
                    }
                }
                let tried = tried.peek();
                chosen.set(
                    found
                        .iter()
                        .find(|o| !tried.contains(o))
                        .or(found.first())
                        .cloned(),
                );
                options.set(found);
                searching.set(false);
            }
        });

        let shown = options.read();
        let content: Element = match (shown.as_slice(), &*error.read()) {
            ([], _) if searching() => label()
                .color(colors.text_secondary)
                .text(if self.retry {
                    "Looking for other routes…"
                } else {
                    "Looking for routes…"
                })
                .into(),
            // Selectable, to copy the reason out.
            ([], Some(error)) => SelectableText::new()
                .width(Size::fill())
                .color(colors.text_secondary)
                .span(if self.retry {
                    format!("No other route: {error}")
                } else {
                    format!("No route: {error}")
                })
                .into(),
            (routes, _) => {
                let mut list = rect().width(Size::fill()).spacing(4.);
                for option in routes {
                    let selected = chosen.read().as_ref() == Some(option);
                    let (routers, networks) = if option.hops.is_empty() {
                        ("Direct".to_string(), "Within Arkade".to_string())
                    } else {
                        (
                            option
                                .hops
                                .iter()
                                .map(|hop| hop.router_name())
                                .collect::<Vec<_>>()
                                .join(" → "),
                            option
                                .hops
                                .first()
                                .map(|hop| network_name(&hop.from))
                                .into_iter()
                                .chain(option.hops.iter().map(|hop| network_name(&hop.to)))
                                .collect::<Vec<_>>()
                                .join(" → "),
                        )
                    };
                    let pick = option.clone();
                    list = list.child(
                        rect()
                            .width(Size::fill())
                            .padding((8., 10.))
                            .spacing(2.)
                            .corner_radius(10.)
                            .background(if selected {
                                ACCENT.with_a(40)
                            } else {
                                Color::TRANSPARENT
                            })
                            .cursor(CursorIcon::Pointer)
                            .on_press(move |_| chosen.set(Some(pick.clone())))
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
                                            .text(routers),
                                    )
                                    .child(
                                        label()
                                            .max_lines(1)
                                            .text(format_msat(option.fee_msat, unit)),
                                    ),
                            )
                            .child(
                                label()
                                    .font_size(12.)
                                    .color(colors.text_secondary)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .text(networks),
                            ),
                    );
                }
                list.into()
            }
        };
        // Only the direct route is listed so far: say how the search for the others goes.
        let others = (!shown.is_empty() && shown.iter().all(|o| o.hops.is_empty()))
            .then(|| match (searching(), &*error.read()) {
                (true, _) => Some("Looking for other routes…".to_string()),
                (false, Some(error)) => Some(format!("No other route: {error}")),
                (false, None) => None,
            })
            .flatten()
            .map(|text| label().color(colors.text_secondary).text(text));
        rect()
            .width(Size::fill())
            .spacing(4.)
            .child(
                label()
                    .font_size(13.)
                    .color(colors.text_secondary)
                    .text(if self.retry {
                        "Try again over"
                    } else {
                        "Route"
                    }),
            )
            .child(content)
            .maybe_child(others)
    }
}

/// The route a payment of the order page went over, once it has one. The routers' names come in
/// after the payment.
#[derive(PartialEq)]
struct PaymentRoute {
    payment_hash: String,
}

impl Component for PaymentRoute {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let unit = use_settings().read().unit;
        let colors = palette();
        let mut changed = use_state(|| 0u64);
        use_future(move || async move {
            let Some(cassis) = wallet.peek_cassis() else {
                return;
            };
            let mut changes = cassis.watch_payments();
            while changes.changed().await.is_ok() {
                *changed.write() += 1;
            }
        });
        let _ = changed.read();
        let info = wallet
            .cassis()
            .and_then(|cassis| cassis.payment_entry(&self.payment_hash)?.cassis)
            .filter(|c| !c.route.is_empty());
        rect().width(Size::fill()).maybe_child(info.map(|c| {
            rect()
                .width(Size::fill())
                .spacing(4.)
                .child(
                    label()
                        .font_size(13.)
                        .color(colors.text_secondary)
                        .text("Route"),
                )
                .child(super::route_rows(&c, unit))
        }))
    }
}

/// The server offers money: the wallet makes an invoice for it, if the payer accepts.
struct ReceiveCard {
    request: InvoiceRequest,
    state: State<Option<Sheet>>,
    receiving: State<Option<Receiving>>,
    session: Rc<RefCell<CopSession>>,
    peer: Option<String>,
}

impl PartialEq for ReceiveCard {
    fn eq(&self, other: &Self) -> bool {
        self.request == other.request
            && self.state == other.state
            && self.receiving == other.receiving
            && Rc::ptr_eq(&self.session, &other.session)
            && self.peer == other.peer
    }
}

impl Component for ReceiveCard {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let unit = use_settings().read().unit;
        let colors = palette();
        let mut busy = use_state(|| false);
        let mut state = self.state;
        let mut receiving = self.receiving;
        let request = self.request.clone();
        let amount = format_amount(request.amount_sat as i64, unit);

        let accept = {
            let (request, session, peer) =
                (request.clone(), self.session.clone(), self.peer.clone());
            move |_| {
                let Some(cassis) = wallet.cassis() else {
                    return;
                };
                busy.set(true);
                let (request, session, peer) = (request.clone(), session.clone(), peer.clone());
                let cop_session = session.borrow().session().to_string();
                spawn(async move {
                    let outcome = cassis
                        .invoice_for_offer(
                            request.amount_sat,
                            request.description.clone(),
                            peer,
                            Some(cop_session),
                        )
                        .await;
                    busy.set(false);
                    match outcome {
                        Ok((invoice, payment_hash)) => {
                            session.borrow_mut().send_invoice(invoice);
                            state.set(None);
                            let expires_at = cassis
                                .payment_entry(&payment_hash)
                                .and_then(|e| e.cassis)
                                .map_or(u64::MAX, |c| c.expires_at);
                            receiving.set(Some(Receiving {
                                payment_hash,
                                amount_sat: request.amount_sat,
                                expires_at,
                                status: ReceivingStatus::Waiting,
                            }));
                            // Bring the history up to date, for the payment's page.
                            wallet.refresh().await;
                        }
                        Err(error) => state.set(Some(Sheet::Message(Err(error)))),
                    }
                });
            }
        };

        rect()
            .width(Size::fill())
            .spacing(14.)
            .child(
                label()
                    .font_size(13.)
                    .color(colors.text_secondary)
                    .text("The server offers you"),
            )
            .child(
                label()
                    .font_size(34.)
                    .font_weight(FontWeight::BOLD)
                    .color(POSITIVE)
                    .text(amount),
            )
            .maybe_child(
                request
                    .description
                    .clone()
                    .map(|d| kv_row("Description", d)),
            )
            .child(
                wide_button(if busy() {
                    "Making the invoice…"
                } else {
                    "Accept"
                })
                .filled()
                .enabled(!busy())
                .on_press(accept),
            )
            .child(
                wide_button("Decline")
                    .flat()
                    .enabled(!busy())
                    .on_press(move |_| state.set(None)),
            )
    }
}
