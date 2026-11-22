use freya::{icons::lucide, prelude::*};

use crate::{
    app::wallet_theme,
    format::format_amount,
    screens::{VerifyPhrase, seed_grid},
    state::{Currency, Network, Settings, Unit},
    storage,
    ui::*,
    wallet::{Status, use_wallet},
};

/// The word to type to confirm wiping the wallet.
const WIPE_WORD: &str = "wipe";

#[derive(Clone, Copy, PartialEq)]
enum Dialog {
    /// Warns before the phrase is shown.
    SeedWarning,
    Seed,
    Verify,
    Wipe,
}

#[derive(PartialEq)]
pub struct SettingsScreen;

impl Component for SettingsScreen {
    fn render(&self) -> impl IntoElement {
        let mut settings = use_settings();
        let mut theme = use_theme();
        let wallet = use_wallet();
        let mut dialog = use_state(|| None::<Dialog>);
        let s = settings.read().clone();
        let backed_up = wallet.model.read().backed_up;

        rect()
            .expanded()
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::fill())
                    .child(page_header("Settings", false))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding((4., 16., 24., 16.))
                            .spacing(20.)
                            .child(section(
                                "Display",
                                rect()
                                    .width(Size::fill())
                                    .child(setting_row(
                                        "Fiat currency",
                                        "Used for conversions",
                                        Select::new()
                                            .selected_item(s.currency.to_string())
                                            .children(Currency::ALL.map(|currency| {
                                                MenuItem::new()
                                                    .selected(s.currency == currency)
                                                    .on_press(move |_| {
                                                        settings.write().currency = currency
                                                    })
                                                    .child(currency.to_string())
                                            })),
                                    ))
                                    .child(divider())
                                    .child(setting_row(
                                        "Bitcoin unit",
                                        "How amounts are shown and typed",
                                        SegmentedButton::new()
                                            .child(
                                                ButtonSegment::new()
                                                    .selected(s.unit == Unit::Sats)
                                                    .on_press(move |_| {
                                                        settings.write().unit = Unit::Sats
                                                    })
                                                    .child("sat"),
                                            )
                                            .child(
                                                ButtonSegment::new()
                                                    .selected(s.unit == Unit::Btc)
                                                    .on_press(move |_| {
                                                        settings.write().unit = Unit::Btc
                                                    })
                                                    .child("BTC"),
                                            ),
                                    ))
                                    .child(divider())
                                    .child(setting_row(
                                        "Dark mode",
                                        "",
                                        Switch::new(WritableSetter::new(s.dark_mode, move |dark| {
                                            settings.write().dark_mode = dark;
                                            theme.set(wallet_theme(dark));
                                        })),
                                    ))
                                    .child(divider())
                                    .child(setting_row(
                                        "Hide balance",
                                        "Tap the balance card to toggle",
                                        Switch::new(WritableSetter::new(
                                            s.hide_balance,
                                            move |hide| settings.write().hide_balance = hide,
                                        )),
                                    )),
                            ))
                            .child(section("Connection", ConnectionSettings))
                            .child(section("Cassis", CassisSettings))
                            .child(section(
                                "Security",
                                rect()
                                    .width(Size::fill())
                                    .maybe_child((!backed_up).then(|| {
                                        rect()
                                            .width(Size::fill())
                                            .padding((10., 0., 4., 0.))
                                            .child(banner(
                                                "Your recovery phrase is not backed up yet. Write it down, then check it.",
                                                NEGATIVE,
                                            ))
                                    }))
                                    .child(action_row(
                                        lucide::key_round(),
                                        "Show recovery phrase",
                                        palette().text_primary,
                                        move || dialog.set(Some(Dialog::SeedWarning)),
                                    ))
                                    .child(divider())
                                    .child(action_row(
                                        lucide::circle_check(),
                                        if backed_up { "Check backup again" } else { "Check backup" },
                                        palette().text_primary,
                                        move || dialog.set(Some(Dialog::Verify)),
                                    ))
                                    .child(divider())
                                    .child(action_row(
                                        lucide::trash_2(),
                                        "Wipe wallet",
                                        NEGATIVE,
                                        move || dialog.set(Some(Dialog::Wipe)),
                                    )),
                            ))
                            .child(section(
                                "About",
                                rect()
                                    .width(Size::fill())
                                    .child(kv_row("Version", env!("CARGO_PKG_VERSION")))
                                    .child(divider())
                                    .child(kv_row("UI toolkit", "Freya")),
                            )),
                    ),
            )
            .child(
                Popup::new()
                    .on_close_request(move |_| dialog.set(None))
                    .map(dialog(), |el, current| match current {
                        Dialog::SeedWarning => el
                            .child(PopupTitle::new("Before you continue".to_string()))
                            .child(PopupContent::new().child(
                                "Your recovery phrase gives full access to your funds. Make sure nobody can see your screen, and never type it into a website or share it with anyone, including support.",
                            ))
                            .child(
                                PopupButtons::new()
                                    .child(
                                        Button::new()
                                            .expanded()
                                            .on_press(move |_| dialog.set(None))
                                            .child("Cancel"),
                                    )
                                    .child(
                                        Button::new()
                                            .expanded()
                                            .filled()
                                            .on_press(move |_| dialog.set(Some(Dialog::Seed)))
                                            .child("Show"),
                                    ),
                            ),
                        Dialog::Seed => el
                            .child(PopupTitle::new("Recovery phrase".to_string()))
                            .child(PopupContent::new().child(stored_seed()))
                            .child(
                                PopupButtons::new()
                                    .child(
                                        Button::new()
                                            .expanded()
                                            .on_press(move |_| dialog.set(None))
                                            .child("Close"),
                                    )
                                    .child(
                                        Button::new()
                                            .expanded()
                                            .filled()
                                            .on_press(move |_| dialog.set(Some(Dialog::Verify)))
                                            .child("I wrote it down"),
                                    ),
                            ),
                        Dialog::Verify => el.child(PopupContent::new().child(VerifyStored {
                            on_close: EventHandler::new(move |_| dialog.set(None)),
                        })),
                        Dialog::Wipe => el.child(WipeDialog {
                            on_close: EventHandler::new(move |_| dialog.set(None)),
                        }),
                    }),
            )
    }
}

/// Network and server URLs. URLs are applied with Save, which reconnects.
#[derive(PartialEq)]
struct ConnectionSettings;

impl Component for ConnectionSettings {
    fn render(&self) -> impl IntoElement {
        let mut settings = use_settings();
        let wallet = use_wallet();
        let s = settings.read().clone();
        let mut ark_server = use_state(|| s.ark_server.clone());
        let mut esplora = use_state(|| s.esplora.clone());
        let mut error = use_state(|| None::<String>);
        let colors = palette();

        let changed =
            ark_server.read().trim() != s.ark_server || esplora.read().trim() != s.esplora;
        let defaults = s.ark_server == s.network.default_ark_server()
            && s.esplora == s.network.default_esplora();
        let status = {
            let model = wallet.model.read();
            match &model.status {
                Status::Connecting => ("Connecting…".to_string(), ACCENT),
                Status::Ready if model.refresh_error.is_some() => (
                    format!(
                        "Connected, but syncing failed: {}",
                        model.refresh_error.clone().unwrap_or_default()
                    ),
                    NEGATIVE,
                ),
                Status::Ready => (format!("Connected to {}", s.network), POSITIVE),
                Status::Failed(e) => (format!("Could not connect: {e}"), NEGATIVE),
                Status::NoWallet => ("No wallet".to_string(), colors.text_secondary),
            }
        };

        let save = move || {
            let (ark, explorer) = (
                ark_server.read().trim().to_string(),
                esplora.read().trim().to_string(),
            );
            for (name, url) in [("Ark server", &ark), ("Esplora server", &explorer)] {
                if !(url.starts_with("http://") || url.starts_with("https://")) || url.len() < 10 {
                    error.set(Some(format!("{name} must be an http:// or https:// URL")));
                    return;
                }
            }
            error.set(None);
            let mut s = settings.write();
            s.ark_server = ark;
            s.esplora = explorer;
        };
        let mut save_ark = save;
        let mut save_esplora = save;
        let mut save_button = save;

        rect()
            .width(Size::fill())
            .child(setting_row(
                "Network",
                "Switches to the wallet's keys on that network",
                Select::new()
                    .selected_item(s.network.to_string())
                    .children(Network::ALL.map(|network| {
                        MenuItem::new()
                            .selected(s.network == network)
                            .on_press(move |_| {
                                let current = settings.read().clone();
                                if current.network == network {
                                    return;
                                }
                                let next = Settings {
                                    currency: current.currency,
                                    unit: current.unit,
                                    hide_balance: current.hide_balance,
                                    dark_mode: current.dark_mode,
                                    relays: current.relays.clone(),
                                    ..Settings::for_network(network)
                                };
                                ark_server.set(next.ark_server.clone());
                                esplora.set(next.esplora.clone());
                                error.set(None);
                                settings.set(next);
                            })
                            .child(network.to_string())
                    })),
            ))
            .child(divider())
            .child(text_setting("Ark server", ark_server, move |_| save_ark()))
            .child(text_setting("Esplora server", esplora, move |_| {
                save_esplora()
            }))
            .maybe_child(error.read().clone().map(|e| {
                rect()
                    .width(Size::fill())
                    .padding((0., 0., 8., 0.))
                    .child(banner(e, NEGATIVE))
            }))
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .spacing(8.)
                    .padding((4., 0., 12., 0.))
                    .child(
                        Button::new()
                            .expanded()
                            .width(Size::flex(1.))
                            .filled()
                            .enabled(changed)
                            .on_press(move |_| save_button())
                            .child("Save & reconnect"),
                    )
                    .child(
                        Button::new()
                            .expanded()
                            .width(Size::flex(1.))
                            .enabled(!defaults || changed)
                            .on_press(move |_| {
                                let network = settings.read().network;
                                ark_server.set(network.default_ark_server().to_string());
                                esplora.set(network.default_esplora().to_string());
                                error.set(None);
                                let mut s = settings.write();
                                s.ark_server = network.default_ark_server().to_string();
                                s.esplora = network.default_esplora().to_string();
                            })
                            .child("Reset to defaults"),
                    ),
            )
            .child(divider())
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .spacing(8.)
                    .padding((12., 0.))
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::px(8.))
                            .height(Size::px(8.))
                            .corner_radius(4.)
                            .background(status.1),
                    )
                    .child(
                        paragraph()
                            .width(Size::flex(1.))
                            .font_size(13.)
                            .color(colors.text_secondary)
                            .span(status.0),
                    )
                    .child(text_button("Retry", ACCENT, move || wallet.reconnect())),
            )
    }
}

/// The wallet on Cassis, and the relays its payments find routes on.
#[derive(PartialEq)]
struct CassisSettings;

impl Component for CassisSettings {
    fn render(&self) -> impl IntoElement {
        let mut settings = use_settings();
        let wallet = use_wallet();
        let current = settings.read().relays.join(", ");
        let mut relays = use_state(|| current.clone());
        let mut error = use_state(|| None::<String>);
        let colors = palette();
        let (cassis, cassis_error) = {
            let model = wallet.model.read();
            (model.cassis.clone(), model.cassis_error.clone())
        };
        let (status, color) = match (&cassis, cassis_error) {
            (Some(c), _) => (format!("Paying and receiving on {}", c.network().0), POSITIVE),
            (None, Some(e)) => (format!("Not on Cassis: {e}"), NEGATIVE),
            (None, None) => ("Starting…".to_string(), ACCENT),
        };

        let mut save = move || {
            let typed = relays.read().clone();
            let mut list = Vec::new();
            for relay in typed.split(',').map(str::trim).filter(|r| !r.is_empty()) {
                match crate::cassis::normalize_relay(relay) {
                    Some(relay) if !list.contains(&relay) => list.push(relay),
                    Some(_) => {}
                    None => {
                        error.set(Some(format!("{relay} is not a wss:// relay")));
                        return;
                    }
                }
            }
            if list.is_empty() {
                error.set(Some("Add at least one relay.".to_string()));
                return;
            }
            error.set(None);
            relays.set(list.join(", "));
            settings.write().relays = list;
        };

        rect()
            .width(Size::fill())
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .spacing(8.)
                    .padding((12., 0.))
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::px(8.))
                            .height(Size::px(8.))
                            .corner_radius(4.)
                            .background(color),
                    )
                    .child(
                        paragraph()
                            .width(Size::flex(1.))
                            .font_size(13.)
                            .color(colors.text_secondary)
                            .span(status),
                    ),
            )
            .maybe_child(cassis.map(|c| {
                rect()
                    .width(Size::fill())
                    .child(divider())
                    .child(copyable_row("Node", &c.node_id()))
            }))
            .child(divider())
            .child(text_setting("Relays", relays, move |_| save()))
            .child(
                paragraph()
                    .width(Size::fill())
                    .padding((0., 0., 8., 0.))
                    .font_size(12.)
                    .color(colors.text_secondary)
                    .span("Where Cassis routes are looked up when a payment needs one. Separate them with commas."),
            )
            .maybe_child(error.read().clone().map(|e| {
                rect()
                    .width(Size::fill())
                    .padding((0., 0., 8., 0.))
                    .child(banner(e, NEGATIVE))
            }))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 0., 12., 0.))
                    .child(
                        Button::new()
                            .expanded()
                            .width(Size::fill())
                            .filled()
                            .enabled(relays.read().trim() != current)
                            .on_press(move |_| save())
                            .child("Save relays"),
                    ),
            )
    }
}

/// Checks the stored phrase against the user's paper copy.
#[derive(PartialEq)]
struct VerifyStored {
    on_close: EventHandler<()>,
}

impl Component for VerifyStored {
    fn render(&self) -> impl IntoElement {
        match storage::load_mnemonic() {
            Ok(Some(mnemonic)) => rect().width(Size::fill()).child(VerifyPhrase {
                mnemonic,
                on_back: self.on_close.clone(),
                on_done: self.on_close.clone(),
            }),
            Ok(None) => rect().child(label().text("No recovery phrase on this device.")),
            Err(e) => rect().child(label().color(NEGATIVE).text(e)),
        }
    }
}

/// Wiping needs the confirmation word typed, and spells out what is at stake.
#[derive(PartialEq)]
struct WipeDialog {
    on_close: EventHandler<()>,
}

impl Component for WipeDialog {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let settings = use_settings();
        let unit = settings.read().unit;
        let confirmation = use_state(String::new);
        let mut error = use_state(|| None::<String>);
        let (total, backed_up) = {
            let model = wallet.model.read();
            (
                model.snapshot.as_ref().map_or(0, |s| s.total_sat()),
                model.backed_up,
            )
        };
        let confirmed = confirmation.read().trim().eq_ignore_ascii_case(WIPE_WORD);
        let on_close = self.on_close.clone();
        let cancel = self.on_close.clone();

        let mut warning = String::from(
            "This deletes the recovery phrase from this device. Funds can only be recovered with the written down phrase.",
        );
        if total > 0 {
            warning.push_str(&format!(
                " This wallet holds {}.",
                format_amount(total as i64, unit)
            ));
        }
        if !backed_up {
            warning.push_str(
                " You have not confirmed a backup of the phrase, so these funds would be lost.",
            );
        }

        rect()
            .width(Size::fill())
            .child(PopupTitle::new("Wipe wallet?".to_string()))
            .child(
                PopupContent::new().child(
                    rect()
                        .width(Size::fill())
                        .spacing(10.)
                        .child(banner(warning, NEGATIVE))
                        .child(label().text(format!("Type \"{WIPE_WORD}\" to confirm")))
                        .child(
                            Input::new(confirmation)
                                .width(Size::fill())
                                .placeholder(WIPE_WORD),
                        )
                        .maybe_child(error.read().clone().map(|e| banner(e, NEGATIVE))),
                ),
            )
            .child(
                PopupButtons::new()
                    .child(
                        Button::new()
                            .expanded()
                            .on_press(move |_| cancel.call(()))
                            .child("Cancel"),
                    )
                    .child(
                        Button::new()
                            .expanded()
                            .filled()
                            .enabled(confirmed)
                            .on_press(move |_| match wallet.wipe() {
                                Ok(()) => on_close.call(()),
                                Err(e) => error.set(Some(e)),
                            })
                            .child("Wipe"),
                    ),
            )
    }
}

fn stored_seed() -> Rect {
    match storage::load_mnemonic() {
        Ok(Some(mnemonic)) => seed_grid(&mnemonic),
        Ok(None) => rect().child(label().text("No recovery phrase on this device.")),
        Err(error) => rect()
            .width(Size::fill())
            .child(label().color(NEGATIVE).text(error)),
    }
}

fn setting_row(title: &'static str, subtitle: &'static str, trailing: impl Into<Element>) -> Rect {
    let colors = palette();
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .cross_align(Alignment::center())
        .spacing(12.)
        .padding((12., 0.))
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(2.)
                .child(label().text(title))
                .maybe(!subtitle.is_empty(), |el| {
                    el.child(
                        label()
                            .font_size(12.)
                            .color(colors.text_secondary)
                            .text(subtitle),
                    )
                }),
        )
        .child(trailing)
}

fn text_setting(
    title: &'static str,
    value: State<String>,
    on_submit: impl FnMut(String) + 'static,
) -> Rect {
    let mut on_submit = on_submit;
    rect()
        .width(Size::fill())
        .spacing(8.)
        .padding((12., 0., 4., 0.))
        .child(label().text(title))
        .child(
            Input::new(value)
                .width(Size::fill())
                .on_submit(move |text: String| on_submit(text)),
        )
}

fn action_row(
    bytes: Bytes,
    title: &'static str,
    color: Color,
    mut on_press: impl FnMut() + 'static,
) -> Rect {
    rect()
        .horizontal()
        .width(Size::fill())
        .cross_align(Alignment::center())
        .spacing(12.)
        .padding((14., 0.))
        .on_press(move |_| on_press())
        .child(icon(bytes, 20., color))
        .child(label().color(color).text(title))
}
