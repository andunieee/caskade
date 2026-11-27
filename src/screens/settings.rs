use freya::{icons::lucide, prelude::*};

use crate::{
    app::wallet_theme,
    ark::on_runtime,
    icons::server_icon,
    picture,
    screens::{VerifyPhrase, seed_grid},
    state::{Currency, Unit},
    storage,
    ui::*,
    wallet::use_wallet,
};

/// Where the source code lives, as the About section shows it.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

#[derive(Clone, Copy, PartialEq)]
enum Dialog {
    /// Warns before the phrase is shown.
    SeedWarning,
    Seed,
    Verify,
}

#[derive(PartialEq)]
pub struct SettingsScreen;

impl Component for SettingsScreen {
    fn render(&self) -> impl IntoElement {
        let mut settings = use_settings();
        let mut theme = use_theme();
        let wallet = use_wallet();
        let mut dialog = use_state(|| None::<Dialog>);
        let insets = crate::insets::use_insets();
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
                            .child(section("Identity", IdentitySettings))
                            .child(section(
                                "Display",
                                rect()
                                    .width(Size::fill())
                                    .child(setting_row(
                                        "Fiat currency",
                                        "Used for conversions",
                                        Select::new()
                                            .cursor(CursorIcon::Pointer)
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
                                                    .cursor(CursorIcon::Pointer)
                                                    .selected(s.unit == Unit::Sats)
                                                    .on_press(move |_| {
                                                        settings.write().unit = Unit::Sats
                                                    })
                                                    .child("sat"),
                                            )
                                            .child(
                                                ButtonSegment::new()
                                                    .cursor(CursorIcon::Pointer)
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
                                        }))
                                        .cursor(CursorIcon::Pointer),
                                    )),
                            ))
                            .child(section("Cassis", CassisSettings))
                            .child(section(
                                "Security",
                                rect()
                                    .width(Size::fill())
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
                                    )),
                            ))
                            .child(section(
                                "About",
                                rect()
                                    .width(Size::fill())
                                    .child(kv_row("Version", env!("CARGO_PKG_VERSION")))
                                    .child(divider())
                                    .child(link_row("Source code", REPOSITORY)),
                            )),
                    ),
            )
            .child(
                Popup::new()
                    .on_close_request(move |_| dialog.set(None))
                    .map(dialog(), |el, current| match current {
                        Dialog::SeedWarning => el
                            .child(PopupTitle::new("Before you continue".to_string()))
                            .child(popup_body(
                                insets,
                                "Your recovery phrase gives full access to your funds. Make sure nobody can see your screen, and never type it into a website or share it with anyone, including support.",
                            ))
                            .child(
                                PopupButtons::new()
                                    .child(
                                        Button::new()
                                            .cursor(CursorIcon::Pointer)
                                            .expanded()
                                            .on_press(move |_| dialog.set(None))
                                            .child("Cancel"),
                                    )
                                    .child(
                                        Button::new()
                                            .cursor(CursorIcon::Pointer)
                                            .expanded()
                                            .filled()
                                            .on_press(move |_| dialog.set(Some(Dialog::Seed)))
                                            .child("Show"),
                                    ),
                            ),
                        Dialog::Seed => el
                            .child(PopupTitle::new("Recovery phrase".to_string()))
                            .child(popup_body(insets, stored_seed()))
                            .child(
                                PopupButtons::new()
                                    .child(
                                        Button::new()
                                            .cursor(CursorIcon::Pointer)
                                            .expanded()
                                            .on_press(move |_| dialog.set(None))
                                            .child("Close"),
                                    )
                                    .child(
                                        Button::new()
                                            .cursor(CursorIcon::Pointer)
                                            .expanded()
                                            .filled()
                                            .on_press(move |_| dialog.set(Some(Dialog::Verify)))
                                            .child("I wrote it down"),
                                    ),
                            ),
                        Dialog::Verify => el.child(popup_body(
                            insets,
                            VerifyStored {
                                on_close: EventHandler::new(move |_| dialog.set(None)),
                            },
                        )),
                    }),
            )
    }
}

/// The body of a popup, which scrolls when the window is too short for it.
fn popup_body(insets: crate::insets::Insets, content: impl Into<Element>) -> PopupContent {
    // Leaves room for the popup's title and buttons.
    let room = (insets.top + insets.bottom + 180.).ceil() as i32;
    PopupContent::new().child(
        ScrollView::new()
            .width(Size::fill())
            .height(Size::auto())
            .max_height(Size::func_data(
                move |ctx| Some(ctx.root - room as f32),
                &room,
            ))
            .child(content),
    )
}

/// The name and picture the payment portal shows payers, for the requests that include them.
#[derive(PartialEq)]
struct IdentitySettings;

impl Component for IdentitySettings {
    fn render(&self) -> impl IntoElement {
        let mut settings = use_settings();
        let identity = settings.read().identity.clone();
        let name = use_state(|| identity.name.clone().unwrap_or_default());
        let mut error = use_state(|| None::<String>);
        let mut busy = use_state(|| false);
        let colors = palette();

        use_side_effect(move || {
            let typed = name.read().trim().to_string();
            let typed = (!typed.is_empty()).then_some(typed);
            if settings.peek().identity.name != typed {
                settings.write().identity.name = typed;
            }
        });

        let choose = move |_| {
            if busy() {
                return;
            }
            busy.set(true);
            spawn(async move {
                let compressed = match picture::pick().await {
                    Some(bytes) => Some(
                        on_runtime(async move {
                            tokio::task::spawn_blocking(move || picture::compress(&bytes))
                                .await
                                .unwrap_or_else(|e| Err(e.to_string()))
                        })
                        .await,
                    ),
                    None => None,
                };
                busy.set(false);
                match compressed {
                    Some(Ok(url)) => {
                        error.set(None);
                        settings.write().identity.picture = Some(url);
                    }
                    Some(Err(e)) => error.set(Some(e)),
                    None => {}
                }
            });
        };

        rect()
            .width(Size::fill())
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .cross_align(Alignment::center())
                    .spacing(12.)
                    .padding((12., 0.))
                    .child(match &identity.picture {
                        Some(picture) => server_icon(Some(picture), 56.),
                        None => icon_badge(
                            lucide::user_round(),
                            56.,
                            colors.text_secondary,
                            colors.border,
                        )
                        .into_element(),
                    })
                    .child(
                        rect()
                            .width(Size::flex(1.))
                            .spacing(2.)
                            .child(label().text("Picture"))
                            .child(
                                label()
                                    .font_size(12.)
                                    .color(colors.text_secondary)
                                    .text("Made small enough to send with your requests"),
                            ),
                    )
                    .child(if busy() {
                        CircularLoader::new().size(22.).into_element()
                    } else {
                        rect()
                            .horizontal()
                            .spacing(8.)
                            .maybe_child(identity.picture.is_some().then(|| {
                                Button::new()
                                    .cursor(CursorIcon::Pointer)
                                    .on_press(move |_| settings.write().identity.picture = None)
                                    .child("Remove")
                            }))
                            .child(
                                Button::new()
                                    .cursor(CursorIcon::Pointer)
                                    .filled()
                                    .on_press(choose)
                                    .child(if identity.picture.is_some() {
                                        "Change"
                                    } else {
                                        "Upload"
                                    }),
                            )
                            .into_element()
                    }),
            )
            .maybe_child(error.read().clone().map(|e| {
                rect()
                    .width(Size::fill())
                    .padding((0., 0., 8., 0.))
                    .child(banner(e, NEGATIVE))
            }))
            .child(divider())
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(8.)
                    .padding((12., 0.))
                    .child(label().text("Name"))
                    .child(
                        Input::new(name)
                            .width(Size::fill())
                            .placeholder("How payers see you"),
                    ),
            )
    }
}

/// The relays as the setting shows them, without the `wss://` they all have.
fn shown(relays: &[String]) -> String {
    relays
        .iter()
        .map(|r| crate::cassis::display_relay(r))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The wallet on Cassis, and the relays its payments find routes on.
#[derive(PartialEq)]
struct CassisSettings;

impl Component for CassisSettings {
    fn render(&self) -> impl IntoElement {
        let mut settings = use_settings();
        let wallet = use_wallet();
        let current = shown(&settings.read().relays);
        let mut relays = use_state(|| current.clone());
        let mut error = use_state(|| None::<String>);
        let colors = palette();
        let (cassis, cassis_error) = {
            let model = wallet.model.read();
            (model.cassis.clone(), model.cassis_error.clone())
        };
        let (status, color) = match (&cassis, cassis_error) {
            (Some(c), _) => (
                format!("Paying and receiving on {}", c.network().0),
                POSITIVE,
            ),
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
                        error.set(Some(format!("{relay} is not a relay")));
                        return;
                    }
                }
            }
            if list.is_empty() {
                error.set(Some("Add at least one relay.".to_string()));
                return;
            }
            error.set(None);
            relays.set(shown(&list));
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
            .child(text_setting("Route sources", relays, move |_| save()))
            .maybe_child(error.read().clone().map(|e| {
                rect()
                    .width(Size::fill())
                    .padding((0., 0., 8., 0.))
                    .child(banner(e, NEGATIVE))
            }))
            .child(
                rect().width(Size::fill()).padding((4., 0., 12., 0.)).child(
                    Button::new()
                        .cursor(CursorIcon::Pointer)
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
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| on_press())
        .child(icon(bytes, 20., color))
        .child(label().color(color).text(title))
}

/// A row that opens `url` in the browser.
fn link_row(title: &'static str, url: &'static str) -> Rect {
    let colors = palette();
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .padding((10., 0.))
        .spacing(12.)
        .cross_align(Alignment::center())
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| Platform::get().open_url(url.to_string()))
        .child(label().color(colors.text_secondary).text(title))
        .child(
            label()
                .width(Size::flex(1.))
                .text_align(TextAlign::End)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .color(ACCENT)
                .text(url.trim_start_matches("https://")),
        )
        .child(icon(lucide::external_link(), 16., ACCENT))
}
