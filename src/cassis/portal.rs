//! The wallet's own payment portal: a Cassis Order Protocol server on the node's receiver endpoint,
//! served while the app runs, that payers reach through the `cop://` links the receive screen
//! shows.
//!
//! A link says all there is to know of what it asks for, in its parameters, so a printed one keeps
//! working:
//!
//! - `amount`: the *simple* flow, where the payer gets the invoice as soon as it connects, with no
//!   page at all. Without it the flow is *custom amount*: the page only asks the payer how much,
//!   then sends the invoice for that;
//! - `currency` (optional): the fiat currency `amount` is in, turned into sats at the price of the
//!   moment the invoice is made. Without it `amount` is in sats. Without `amount`, the payer types
//!   how much in that currency, and the page shows what it is in sats as they type;
//! - `description` (optional): the invoice's description;
//! - `identity=1` (optional): the portal shows the payer the name and picture of the settings;
//! - `note=1` (optional): the page lets the payer leave a note, which comes back with the payment
//!   (see [`super::store::Extras`]) and is not the invoice's description;
//! - `reuse=1` (optional): the link may start any number of flows. Without it the portal tells the
//!   payer's wallet the link is single use (the `mode` of its metadata), so scanning it again goes
//!   back to the same flow instead of starting another.
//!
//! A payer can change the parameters of a link, but all that gets them is an invoice for what they
//! asked for: what was received is what the invoices say, never what the link said. The receive
//! screen tells which invoices are for its link by the parameters they were asked with.
//!
//! The portal remembers the flows (the `session` of each `hello`) while the app runs, so a payer
//! who reconnects gets the same invoice and page back. One who asks to resume (`force_resume`) a
//! flow it does not know, as after a restart, is told `session_not_found`.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Mutex, MutexGuard, Weak},
    time::Duration,
};

use cassis_core::{Invoice, unix_now};
use hypereffect::{
    Action, Close, Handler, Map, Metadata, RendererMessage, ServerMessage, Value, cel, json,
    message::{encode_line, parse_line},
    vtree::{self, button, column, image, input, notice, row, text},
};
use iroh::{
    Endpoint,
    endpoint::{Connection, RecvStream, SendStream},
};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::{Cassis, Inner};
use crate::{
    state::{Currency, Identity},
    storage,
};

const ALPN: &[u8] = b"cassis-order";
/// The longest note a payer may leave, in characters.
const MAX_NOTE_CHARS: usize = 280;
/// The close reason for a `force_resume` of a flow the portal does not know.
const SESSION_NOT_FOUND: &str = "session_not_found";
/// How many flows are remembered: the oldest is forgotten first.
const MAX_SESSIONS: usize = 512;

/// How much a link asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Amount {
    Sats(u64),
    /// An amount of fiat, turned into sats when the invoice is made.
    Fiat(f64, Currency),
}

impl Amount {
    /// The `amount` and `currency` parameters of a link.
    fn params(self) -> (String, Option<String>) {
        match self {
            Amount::Sats(sats) => (sats.to_string(), None),
            Amount::Fiat(value, Currency::Jpy) => (format!("{value:.0}"), Some("JPY".into())),
            Amount::Fiat(value, currency) => (format!("{value:.2}"), Some(currency.to_string())),
        }
    }

    /// The sats it stands for at the price of the moment.
    async fn sats(self) -> Result<u64, String> {
        match self {
            Amount::Sats(sats) => Ok(sats),
            Amount::Fiat(value, currency) => {
                let price = crate::price::current(currency).await?;
                Some((value / price * 100_000_000.).round())
                    .filter(|sats| *sats >= 1. && sats.is_finite())
                    .map(|sats| sats as u64)
                    .ok_or_else(|| "this amount is less than a sat".to_string())
            }
        }
    }
}

/// What a link of the receive screen asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkTerms {
    /// Without one, the payer chooses.
    pub amount: Option<Amount>,
    /// The currency the payer types the amount in, when they choose it: sats without one.
    pub currency: Option<Currency>,
    pub description: Option<String>,
    /// Show the payer the name and picture of the settings.
    pub identity: bool,
    /// Let the payer leave a note.
    pub note: bool,
    /// Let the link start any number of flows, instead of one.
    pub reuse: bool,
}

impl LinkTerms {
    /// The link's fragment parameters, as the `hello` brings them back.
    fn params(&self) -> BTreeMap<String, String> {
        let mut params = BTreeMap::new();
        if let Some(amount) = self.amount {
            let (amount, currency) = amount.params();
            params.insert("amount".into(), amount);
            if let Some(currency) = currency {
                params.insert("currency".into(), currency);
            }
        } else if let Some(currency) = self.currency {
            params.insert("currency".into(), currency.to_string());
        }
        if let Some(description) = &self.description {
            params.insert("description".into(), description.clone());
        }
        if self.identity {
            params.insert("identity".into(), "1".into());
        }
        if self.note {
            params.insert("note".into(), "1".into());
        }
        if self.reuse {
            params.insert("reuse".into(), "1".into());
        }
        params
    }
}

/// What the page of a custom amount flow says under the amount.
#[derive(Clone)]
enum Status {
    None,
    Error(String),
    Sent(u64),
    Paid(u64),
}

/// A flow the portal remembers, by its `session`.
#[derive(Clone)]
struct Session {
    /// The last invoice sent in it.
    invoice: Option<Invoice>,
    status: Status,
    /// When it was last connected.
    at: u64,
}

/// The portal of one recovery phrase: it outlives reconnections to the Ark server, and issues its
/// invoices from whichever wallet is current.
pub(super) struct Portal {
    endpoint: tokio::sync::OnceCell<Endpoint>,
    wallet: Mutex<Weak<Inner>>,
    sessions: Mutex<HashMap<String, Session>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Portal {
    pub(super) fn new() -> Self {
        Self {
            endpoint: tokio::sync::OnceCell::new(),
            wallet: Mutex::new(Weak::new()),
            sessions: Mutex::default(),
        }
    }

    /// Issue the portal's invoices from `wallet` from now on.
    pub(super) fn serve_for(&self, wallet: &Cassis) {
        *lock(&self.wallet) = std::sync::Arc::downgrade(&wallet.0);
    }

    fn wallet(&self) -> Result<Cassis, String> {
        lock(&self.wallet)
            .upgrade()
            .map(Cassis)
            .ok_or_else(|| "this wallet is not on Cassis right now".to_string())
    }

    /// The portal's endpoint, the node's receiver endpoint, served the first time it is asked
    /// for. Runs on the Ark runtime.
    pub(super) async fn endpoint(self: &std::sync::Arc<Self>) -> Result<&Endpoint, String> {
        self.endpoint
            .get_or_try_init(|| async {
                let wallet = self.wallet()?;
                let transport = wallet.0.node.transport();
                let portal = self.clone();
                transport.accept(
                    ALPN,
                    std::sync::Arc::new(move |connection| {
                        tokio::spawn(portal.clone().serve(connection));
                    }),
                );
                let endpoint = transport.endpoint().clone();
                // Long enough to learn the relay the links name.
                let _ = tokio::time::timeout(Duration::from_secs(10), endpoint.online()).await;
                Ok(endpoint)
            })
            .await
    }

    async fn serve(self: std::sync::Arc<Self>, connection: Connection) {
        let Ok((send, recv)) = connection.accept_bi().await else {
            return;
        };
        let mut flow = Flow {
            portal: self,
            send,
            session: String::new(),
            page: None,
            minimum: 0,
            watcher: None,
        };
        if let Err(error) = flow.run(recv).await {
            log::warn!("portal flow ended: {error}");
        }
        // Let the last lines (a `close`, say) reach the payer before hanging up.
        let _ = flow.send.finish();
        let _ = tokio::time::timeout(Duration::from_secs(5), connection.closed()).await;
        connection.close(0u32.into(), b"done");
    }

    /// A link to the portal asking for `terms`.
    pub(super) async fn receive_link(
        self: &std::sync::Arc<Self>,
        terms: LinkTerms,
    ) -> Result<String, String> {
        self.wallet()?;
        let endpoint = self.endpoint().await?;
        let mut uri = format!("cop://{}", endpoint.id());
        if let Some(relay) = endpoint.addr().relay_urls().next() {
            uri.push_str(&format!("?_relay={}", encode(&relay.to_string())));
        }
        let fragment: Vec<_> = terms
            .params()
            .iter()
            .map(|(key, value)| format!("{key}={}", encode(value)))
            .collect();
        if !fragment.is_empty() {
            uri.push('#');
            uri.push_str(&fragment.join("&"));
        }
        Ok(uri)
    }

    /// Issue the invoice for a link.
    async fn link_invoice(
        &self,
        ask: &Ask,
        amount_sat: u64,
        note: Option<String>,
    ) -> Result<Invoice, String> {
        self.wallet()?
            .issue_invoice(amount_sat, ask.description.clone(), None, None, note)
            .await
    }

    /// The smallest amount an invoice can ask for, from the wallet's server.
    async fn minimum_invoice_sat(&self) -> Result<u64, String> {
        self.wallet()?.minimum_invoice_sat().await
    }

    fn session(&self, id: &str) -> Option<Session> {
        lock(&self.sessions).get(id).cloned()
    }

    fn keep(&self, id: &str, edit: impl FnOnce(&mut Session)) {
        let mut sessions = lock(&self.sessions);
        if !sessions.contains_key(id) && sessions.len() >= MAX_SESSIONS {
            let oldest = sessions
                .iter()
                .min_by_key(|(_, s)| s.at)
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                sessions.remove(&oldest);
            }
        }
        let session = sessions.entry(id.to_owned()).or_insert(Session {
            invoice: None,
            status: Status::None,
            at: unix_now(),
        });
        session.at = unix_now();
        edit(session);
    }
}

/// What a link asks for, from the parameters of the `hello`.
struct Ask {
    amount: Option<Amount>,
    /// The currency the payer types the amount in, when they choose it.
    currency: Option<Currency>,
    description: Option<String>,
    /// Who the payer is paying, when the link shows it.
    identity: Option<Identity>,
    note: bool,
    /// The link may start any number of flows.
    reuse: bool,
}

impl Ask {
    fn read(params: &BTreeMap<String, String>) -> Result<Self, String> {
        const INVALID: &str = "this link asks for no valid amount";
        let currency = match params.get("currency") {
            Some(currency) => Some(
                Currency::ALL
                    .into_iter()
                    .find(|c| c.to_string().eq_ignore_ascii_case(currency))
                    .ok_or("this link asks for a currency the wallet does not know")?,
            ),
            None => None,
        };
        let amount = match (params.get("amount"), currency) {
            (Some(amount), None) => Some(Amount::Sats(
                amount
                    .parse()
                    .ok()
                    .filter(|sats| *sats > 0)
                    .ok_or(INVALID)?,
            )),
            (Some(amount), Some(currency)) => {
                let value = amount
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v > 0.)
                    .ok_or(INVALID)?;
                Some(Amount::Fiat(value, currency))
            }
            (None, _) => None,
        };
        let flag = |key: &str| params.get(key).is_some_and(|v| v == "1");
        Ok(Self {
            currency: currency.filter(|_| amount.is_none()),
            amount,
            description: params.get("description").filter(|d| !d.is_empty()).cloned(),
            identity: flag("identity")
                .then(storage::load_identity)
                .filter(|i| !i.is_empty()),
            note: flag("note"),
            reuse: flag("reuse"),
        })
    }
}

/// What a `hello` says: the link's parameters, the flow's `session`, and whether the payer asks to
/// resume it and nothing else.
#[derive(Debug, PartialEq)]
struct Hello {
    params: BTreeMap<String, String>,
    session: String,
    force_resume: bool,
}

impl Hello {
    fn read(body: &Map<String, Value>) -> Self {
        let params = body
            .get("params")
            .and_then(Value::as_object)
            .map(|params| {
                params
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            params,
            session: body
                .get("session")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            force_resume: body.get("force_resume").and_then(Value::as_bool) == Some(true),
        }
    }
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The note the payer typed, if any.
fn note_of(value: Option<&Value>) -> Option<String> {
    let note = value?.as_str()?.trim();
    (!note.is_empty()).then(|| note.chars().take(MAX_NOTE_CHARS).collect())
}

/// An amount of fiat as the payer typed it, like [`amount_of`].
fn fiat_of(value: Option<&Value>, currency: Currency) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => crate::format::parse_fiat(s.trim(), currency),
        _ => None,
    }
    .filter(|v| v.is_finite() && *v > 0.)
}

/// The sats a bitcoin is worth at `price`, the rate the page converts the payer's fiat at.
fn sats_per_unit(price: f64) -> f64 {
    100_000_000. / price
}

/// An amount as the payer typed it: a number input may send a number or a string.
fn amount_of(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|sats| *sats > 0)
}

/// An invoice that can still be paid.
fn payable(invoice: &Option<Invoice>) -> Option<&Invoice> {
    invoice
        .as_ref()
        .filter(|i| i.body.expires_at > unix_now() + 30)
}

/// One payer on the portal.
struct Flow {
    portal: std::sync::Arc<Portal>,
    send: SendStream,
    session: String,
    /// The page the payer was last sent.
    page: Option<vtree::Node>,
    /// The smallest amount its invoices may ask for, once the server has said.
    minimum: u64,
    /// Tells when the last invoice sent is paid.
    watcher: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Flow {
    fn drop(&mut self) {
        if let Some(watcher) = self.watcher.take() {
            watcher.abort();
        }
    }
}

impl Flow {
    async fn send(&mut self, lines: String) -> Result<(), String> {
        self.send
            .write_all(lines.as_bytes())
            .await
            .map_err(|e| format!("send: {e}"))
    }

    async fn redraw(&mut self, ask: &Ask, status: Status) -> Result<(), String> {
        let new = page(ask, &status, self.minimum);
        let messages = match &self.page {
            Some(old) => vtree::diff(old, &new),
            None => vtree::render(&new),
        };
        self.send(messages.iter().map(ServerMessage::to_line).collect())
            .await?;
        self.page = Some(new);
        self.portal.keep(&self.session, |s| s.status = status);
        Ok(())
    }

    async fn send_invoice(&mut self, invoice: &Invoice) -> Result<(), String> {
        let body = json!({ "invoice": invoice });
        self.send(encode_line("invoice", &body)).await?;
        let invoice = invoice.clone();
        self.portal
            .keep(&self.session, |s| s.invoice = Some(invoice));
        Ok(())
    }

    async fn run(&mut self, recv: RecvStream) -> Result<(), String> {
        let mut lines = BufReader::new(recv).lines();
        let hello = match lines.next_line().await.map_err(|e| e.to_string())? {
            Some(line) => match RendererMessage::parse(&line) {
                Ok(RendererMessage::Hello(body)) => Hello::read(&body),
                _ => return Err("the flow does not start with a hello".into()),
            },
            None => return Ok(()),
        };
        if hello.session.is_empty() {
            self.send(Close::new("session_required").to_line()).await?;
            return Ok(());
        }
        self.session = hello.session.clone();
        let earlier = self.portal.session(&hello.session);
        if hello.force_resume && earlier.is_none() {
            self.send(Close::new(SESSION_NOT_FOUND).to_line()).await?;
            return Ok(());
        }
        self.portal.keep(&hello.session, |_| {});

        let ask = Ask::read(&hello.params);
        let mut metadata = Metadata::new();
        // Even a link that cannot be paid is single use unless it says otherwise.
        if !ask.as_ref().is_ok_and(|ask| ask.reuse) {
            metadata = metadata.extra("mode", "single_use");
        }
        if let Ok(ask) = &ask {
            if let Some(identity) = &ask.identity {
                if let Some(name) = &identity.name {
                    metadata = metadata.name(name);
                }
                if let Some(picture) = &identity.picture {
                    metadata = metadata.icon(picture);
                }
            }
            if let Some(description) = &ask.description {
                metadata = metadata.description(description);
            }
        }
        self.send(ServerMessage::from(metadata).to_line()).await?;

        let ask = match ask {
            Ok(ask) => ask,
            Err(error) => return self.fail(error, &mut lines).await,
        };
        let earlier_invoice = earlier.as_ref().and_then(|s| payable(&s.invoice).cloned());
        match ask.amount {
            // Simple: the invoice straight away, and no page. A payer back in the same flow gets
            // the same invoice, while it can be paid.
            Some(amount) => {
                let invoice = match earlier_invoice {
                    Some(invoice) => invoice,
                    None => {
                        let sats = match amount.sats().await {
                            Ok(sats) => sats,
                            Err(error) => return self.fail(error, &mut lines).await,
                        };
                        self.portal.link_invoice(&ask, sats, None).await?
                    }
                };
                self.send_invoice(&invoice).await?;
                drain(&mut lines).await
            }
            // Custom amount: ask how much, then send the invoice for it.
            None => {
                self.minimum = match self.portal.minimum_invoice_sat().await {
                    Ok(minimum) => minimum,
                    Err(error) => return self.fail(error, &mut lines).await,
                };
                let (paid_tx, mut paid_rx) = tokio::sync::mpsc::unbounded_channel();
                let mut signals = json!({"pay": {"amount": "", "note": ""}});
                // The rate the page shows the payer's fiat in sats at, as they type.
                if let Some(currency) = ask.currency {
                    match crate::price::current(currency).await {
                        Ok(price) => signals["rate"] = json!(sats_per_unit(price)),
                        Err(error) => {
                            return self
                                .fail(format!("No exchange rate right now: {error}"), &mut lines)
                                .await;
                        }
                    }
                }
                self.send(ServerMessage::signal(signals).to_line()).await?;
                let status = earlier.map_or(Status::None, |s| s.status);
                self.redraw(&ask, status.clone()).await?;
                if let (Status::Sent(sats), Some(invoice)) = (status, earlier_invoice) {
                    self.send_invoice(&invoice).await?;
                    self.watch(&invoice, sats, &paid_tx);
                }
                loop {
                    tokio::select! {
                        line = lines.next_line() => {
                            let Some(line) = line.map_err(|e| e.to_string())? else {
                                return Ok(());
                            };
                            if let Ok(RendererMessage::Action(action)) = RendererMessage::parse(&line) {
                                self.action(&ask, action, &paid_tx).await?;
                            }
                        }
                        Some(sats) = paid_rx.recv() => {
                            self.redraw(&ask, Status::Paid(sats)).await?;
                        }
                    }
                }
            }
        }
    }

    /// Show the payer why the link cannot be paid, and wait for it to leave.
    async fn fail(
        &mut self,
        error: impl Into<String>,
        lines: &mut tokio::io::Lines<BufReader<RecvStream>>,
    ) -> Result<(), String> {
        let page = column("page").child(notice("status").variant("failure").text(error.into()));
        self.send(
            vtree::render(&page)
                .iter()
                .map(ServerMessage::to_line)
                .collect(),
        )
        .await?;
        drain(lines).await
    }

    async fn action(
        &mut self,
        ask: &Ask,
        action: Action,
        paid: &tokio::sync::mpsc::UnboundedSender<u64>,
    ) -> Result<(), String> {
        if action.name != "continue" {
            log::debug!("portal: unknown action {}", action.name);
            return Ok(());
        }
        let typed = action.signal("pay.amount");
        let sats = match ask.currency {
            None => amount_of(typed),
            // The rate of the moment, which the page is told of too.
            Some(currency) => match fiat_of(typed, currency) {
                Some(value) => match crate::price::current(currency).await {
                    Ok(price) => {
                        let rate = sats_per_unit(price);
                        self.send(ServerMessage::signal(json!({ "rate": rate })).to_line())
                            .await?;
                        Some((value * rate).round() as u64).filter(|sats| *sats > 0)
                    }
                    Err(error) => {
                        let error = format!("No exchange rate right now: {error}");
                        return self.redraw(ask, Status::Error(error)).await;
                    }
                },
                None => None,
            },
        };
        let Some(sats) = sats else {
            let hint = match ask.currency {
                Some(Currency::Jpy) => "Type how much to pay, in whole JPY.".to_string(),
                Some(currency) => format!("Type how much to pay, in {currency}."),
                None => "Type how many sats to pay.".to_string(),
            };
            return self.redraw(ask, Status::Error(hint)).await;
        };
        if sats < self.minimum.max(1) {
            return self
                .redraw(
                    ask,
                    Status::Error(format!(
                        "The smallest amount is {} sats, the server's dust limit.",
                        self.minimum
                    )),
                )
                .await;
        }
        let note = ask
            .note
            .then(|| note_of(action.signal("pay.note")))
            .flatten();
        let invoice = match self.portal.link_invoice(ask, sats, note).await {
            Ok(invoice) => invoice,
            Err(error) => return self.redraw(ask, Status::Error(error)).await,
        };
        self.send_invoice(&invoice).await?;
        self.redraw(ask, Status::Sent(sats)).await?;
        self.watch(&invoice, sats, paid);
        Ok(())
    }

    /// Tell `paid` when `invoice` is paid. Only the last invoice sent is watched: the page speaks
    /// of that one.
    fn watch(
        &mut self,
        invoice: &Invoice,
        sats: u64,
        paid: &tokio::sync::mpsc::UnboundedSender<u64>,
    ) {
        if let Some(watcher) = self.watcher.take() {
            watcher.abort();
        }
        let Ok(wallet) = self.portal.wallet() else {
            return;
        };
        let paid = paid.clone();
        let (hash, expires_at) = (
            invoice.body.payment_hash.to_string(),
            invoice.body.expires_at,
        );
        self.watcher = Some(tokio::spawn(async move {
            // The claim is written to the store, which tells of it; the timer only ends the
            // wait when the invoice runs out.
            let mut changes = wallet.watch_payments();
            let left = expires_at.saturating_sub(unix_now());
            let deadline = tokio::time::Instant::now() + Duration::from_secs(left);
            loop {
                if wallet.is_settled(&hash) {
                    let _ = paid.send(sats);
                    return;
                }
                tokio::select! {
                    changed = changes.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    _ = tokio::time::sleep_until(deadline) => return,
                }
            }
        }));
    }
}

/// Read what the payer sends until it closes the flow: nothing more is asked of it.
async fn drain(lines: &mut tokio::io::Lines<BufReader<RecvStream>>) -> Result<(), String> {
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        if let Ok((tag, _)) = parse_line(&line) {
            log::debug!("portal: ignoring {tag}");
        }
    }
    Ok(())
}

/// What the payer's fiat is in sats at the rate the page was told of, while it reads as an amount.
const IN_SATS: &str = "string(s.pay.amount).replace(',', '.').matches('^[0-9]*[.]?[0-9]+$') \
    ? '≈ ' + string(int(double(string(s.pay.amount).replace(',', '.')) * s.rate + 0.5)) + ' sat' \
    : ''";

/// The page of a custom amount flow.
fn page(ask: &Ask, status: &Status, minimum: u64) -> vtree::Node {
    let status = match status {
        Status::None => None,
        Status::Error(error) => Some(notice("status").variant("failure").text(error.as_str())),
        Status::Sent(sats) => Some(
            notice("status")
                .variant("info")
                .text(format!("Pay the invoice for {sats} sats in your wallet.")),
        ),
        Status::Paid(sats) => Some(
            notice("status")
                .variant("success")
                .text(format!("Paid {sats} sats, thank you!")),
        ),
    };
    let name = ask.identity.as_ref().and_then(|i| i.name.as_deref());
    let picture = ask.identity.as_ref().and_then(|i| i.picture.as_deref());
    let title = text("title").variant("h1").text(match name {
        Some(name) => format!("Pay {name}"),
        None => "Pay".to_string(),
    });
    column("page")
        .child(match picture {
            Some(picture) => row("payee")
                .child(
                    image("picture")
                        .variant("avatar")
                        .set("src", picture)
                        .set("alt", name.unwrap_or_default()),
                )
                .child(title),
            None => title,
        })
        .children(
            ask.description
                .as_deref()
                .map(|d| text("description").text(d)),
        )
        .child(
            input("amount")
                .variant("number")
                .label(match ask.currency {
                    Some(currency) => format!("Amount ({currency})"),
                    None => "Amount (sats)".to_string(),
                })
                .placeholder(match ask.currency {
                    Some(Currency::Jpy) => "1500",
                    Some(_) => "12.50",
                    None => "1000",
                })
                .bind("pay.amount"),
        )
        .children((minimum > 0).then(|| text("minimum").text(format!("At least {minimum} sats."))))
        .children(ask.currency.map(|_| text("sats").text(cel(IN_SATS))))
        .children(ask.note.then(|| {
            input("note")
                .label("Note (optional)")
                .placeholder("A message for the payee")
                .bind("pay.note")
        }))
        .children(status)
        .child(
            button("continue")
                .variant("primary")
                .label("Continue")
                .on_press(Handler::action("continue")),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_typed_amounts() {
        assert_eq!(amount_of(Some(&json!(21))), Some(21));
        assert_eq!(amount_of(Some(&json!(" 1000 "))), Some(1000));
        assert_eq!(amount_of(Some(&json!(0))), None);
        assert_eq!(amount_of(Some(&json!("-3"))), None);
        assert_eq!(amount_of(Some(&json!("lots"))), None);
        assert_eq!(amount_of(None), None);
    }

    #[test]
    fn encodes_parameters() {
        assert_eq!(
            encode("Two coffees & a cake"),
            "Two%20coffees%20%26%20a%20cake"
        );
        let uri = freya_cop::CopUri::parse(&format!(
            "cop://{}#name=Caskade&description={}",
            "ab".repeat(32),
            encode("café=1&2")
        ))
        .unwrap();
        assert_eq!(
            uri.params.get("description").map(String::as_str),
            Some("café=1&2")
        );
    }

    #[test]
    fn reads_hellos() {
        let body = |v: Value| v.as_object().unwrap().clone();
        let hello = Hello::read(&body(json!({
            "params": {"amount": "21", "n": 3},
            "session": "abc",
            "force_resume": true,
        })));
        assert_eq!(hello.params.get("amount").map(String::as_str), Some("21"));
        // Values that are not strings are ignored.
        assert!(!hello.params.contains_key("n"));
        assert_eq!(hello.session, "abc");
        assert!(hello.force_resume);

        let bare = Hello::read(&body(json!({"session": "abc"})));
        assert!(bare.params.is_empty());
        assert!(!bare.force_resume);
        assert!(Hello::read(&Map::new()).session.is_empty());
    }

    #[test]
    fn reads_links() {
        let params = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>()
        };
        let ask = Ask::read(&params(&[("amount", "21"), ("description", "")])).unwrap();
        assert_eq!(ask.amount, Some(Amount::Sats(21)));
        assert_eq!(ask.description, None);
        assert!(!ask.note);
        assert!(Ask::read(&params(&[("amount", "0")])).is_err());
        assert_eq!(Ask::read(&params(&[])).unwrap().amount, None);

        let fiat = Ask::read(&params(&[("amount", "12.50"), ("currency", "eur")])).unwrap();
        assert_eq!(fiat.amount, Some(Amount::Fiat(12.5, Currency::Eur)));
        assert!(Ask::read(&params(&[("amount", "1"), ("currency", "XYZ")])).is_err());
        assert!(Ask::read(&params(&[("amount", "-1"), ("currency", "USD")])).is_err());
        assert!(Ask::read(&params(&[("note", "1")])).unwrap().note);

        let typed_in = Ask::read(&params(&[("currency", "usd")])).unwrap();
        assert_eq!(typed_in.amount, None);
        assert_eq!(typed_in.currency, Some(Currency::Usd));
        assert_eq!(fiat.currency, None);
        assert!(!Ask::read(&params(&[])).unwrap().reuse);
        assert!(!Ask::read(&params(&[("reuse", "true")])).unwrap().reuse);
        assert!(Ask::read(&params(&[("reuse", "1")])).unwrap().reuse);
    }

    #[test]
    fn links_carry_their_terms() {
        let terms = LinkTerms {
            amount: Some(Amount::Fiat(12.5, Currency::Usd)),
            description: Some("Two coffees".into()),
            ..LinkTerms::default()
        };
        let params = terms.params();
        assert_eq!(params.get("amount").map(String::as_str), Some("12.50"));
        assert_eq!(params.get("currency").map(String::as_str), Some("USD"));
        assert!(!params.contains_key("name") && !params.contains_key("request"));
        let ask = Ask::read(&params).unwrap();
        assert_eq!(ask.amount, terms.amount);
        assert_eq!(ask.description, terms.description);

        let open = LinkTerms {
            note: true,
            identity: true,
            reuse: true,
            ..LinkTerms::default()
        }
        .params();
        assert_eq!(open.get("note").map(String::as_str), Some("1"));
        assert_eq!(open.get("identity").map(String::as_str), Some("1"));
        assert!(Ask::read(&open).unwrap().reuse);
        assert!(LinkTerms::default().params().is_empty());

        let typed_in = LinkTerms {
            currency: Some(Currency::Eur),
            ..LinkTerms::default()
        }
        .params();
        assert_eq!(typed_in.get("currency").map(String::as_str), Some("EUR"));
        assert!(!typed_in.contains_key("amount"));
    }

    #[test]
    fn reads_notes() {
        assert_eq!(note_of(Some(&json!("  hi  "))), Some("hi".into()));
        assert_eq!(note_of(Some(&json!(" "))), None);
        assert_eq!(note_of(Some(&json!(3))), None);
        let long = "é".repeat(MAX_NOTE_CHARS + 10);
        assert_eq!(
            note_of(Some(&json!(long))).unwrap().chars().count(),
            MAX_NOTE_CHARS
        );
    }

    #[test]
    fn forgets_the_oldest_flow() {
        let portal = Portal::new();
        for i in 0..MAX_SESSIONS {
            portal.keep(&i.to_string(), |s| s.at = i as u64);
        }
        // `keep` stamps the time: give them distinct ones again, oldest first.
        for (i, session) in lock(&portal.sessions).iter_mut() {
            session.at = i.parse().unwrap();
        }
        portal.keep("new", |_| {});
        assert_eq!(lock(&portal.sessions).len(), MAX_SESSIONS);
        assert!(portal.session("0").is_none());
        assert!(portal.session("new").is_some());
    }
}
