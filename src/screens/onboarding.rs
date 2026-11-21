use bip39::Mnemonic;
use freya::{icons::lucide, prelude::*};
use rand::seq::index::sample;

use crate::{
    state::{Network, Settings},
    storage,
    ui::*,
    wallet::use_wallet,
};

#[derive(Clone, PartialEq)]
enum Step {
    Choose,
    Create(Mnemonic),
    Verify(Mnemonic),
    Restore,
}

/// Shown until the device holds a recovery phrase: create a new wallet or restore one.
#[derive(PartialEq)]
pub struct OnboardingScreen;

impl Component for OnboardingScreen {
    fn render(&self) -> impl IntoElement {
        let mut step = use_state(|| Step::Choose);
        let insets = crate::insets::use_insets();

        let content = match step.read().clone() {
            Step::Choose => choose(step).into_element(),
            Step::Create(mnemonic) => ShowPhrase {
                mnemonic,
                on_back: EventHandler::new(move |_| step.set(Step::Choose)),
                on_written: EventHandler::new(move |m: Mnemonic| step.set(Step::Verify(m))),
            }
            .into_element(),
            Step::Verify(mnemonic) => VerifyPhrase {
                mnemonic: mnemonic.clone(),
                on_back: EventHandler::new(move |_| step.set(Step::Create(mnemonic.clone()))),
                // Saving the phrase switches the app away from onboarding.
                on_done: EventHandler::new(|_| {}),
            }
            .into_element(),
            Step::Restore => RestorePhrase {
                on_back: EventHandler::new(move |_| step.set(Step::Choose)),
            }
            .into_element(),
        };

        rect()
            .expanded()
            .padding((insets.top, insets.right, insets.bottom, insets.left))
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::fill())
                    .child(content),
            )
    }
}

fn choose(mut step: State<Step>) -> Rect {
    let colors = palette();
    let mut settings = use_settings();
    let network = settings.read().network;

    rect()
        .width(Size::fill())
        .padding((48., 24., 24., 24.))
        .spacing(18.)
        .cross_align(Alignment::center())
        .child(icon_badge(lucide::layers(), 84., Color::WHITE, ACCENT))
        .child(
            label()
                .font_size(30.)
                .font_weight(FontWeight::BOLD)
                .text("Caskade"),
        )
        .child(
            paragraph()
                .width(Size::fill())
                .text_align(TextAlign::Center)
                .color(colors.text_secondary)
                .span("A bitcoin wallet for Ark: instant offchain payments that you can always take back onchain."),
        )
        .child(
            rect()
                .width(Size::fill())
                .spacing(8.)
                .padding((12., 0.))
                .cross_align(Alignment::center())
                .child(
                    label()
                        .font_size(13.)
                        .color(colors.text_secondary)
                        .text("Network"),
                )
                .child(
                    SegmentedButton::new().children(Network::ALL.map(|n| {
                        ButtonSegment::new()
                            .selected(network == n)
                            .on_press(move |_| {
                                let current = settings.read().clone();
                                if current.network != n {
                                    settings.set(Settings {
                                        currency: current.currency,
                                        unit: current.unit,
                                        hide_balance: current.hide_balance,
                                        dark_mode: current.dark_mode,
                                        ..Settings::for_network(n)
                                    });
                                }
                            })
                            .child(n.to_string())
                    })),
                ),
        )
        .maybe_child((network == Network::Mainnet).then(|| {
            banner(
                "Mainnet uses real bitcoin. This wallet is young software, only use amounts you can afford to lose.",
                NEGATIVE,
            )
        }))
        .child(
            Button::new()
                .expanded()
                .width(Size::fill())
                .filled()
                .on_press(move |_| step.set(Step::Create(storage::generate_mnemonic())))
                .child("Create a new wallet"),
        )
        .child(
            Button::new()
                .expanded()
                .width(Size::fill())
                .on_press(move |_| step.set(Step::Restore))
                .child("Restore from recovery phrase"),
        )
}

fn back_header(title: &'static str, on_back: EventHandler<()>) -> Rect {
    let colors = palette();
    rect()
        .horizontal()
        .width(Size::fill())
        .padding((14., 16., 10., 16.))
        .spacing(8.)
        .cross_align(Alignment::center())
        .child(
            rect()
                .padding(6.)
                .corner_radius(99.)
                .background(colors.surface_secondary)
                .on_press(move |_| on_back.call(()))
                .child(icon(lucide::chevron_left(), 22., colors.text_primary)),
        )
        .child(
            label()
                .font_size(24.)
                .font_weight(FontWeight::BOLD)
                .text(title),
        )
}

/// The words of a recovery phrase in a numbered grid.
pub fn seed_grid(mnemonic: &Mnemonic) -> Rect {
    let colors = palette();
    let words: Vec<String> = mnemonic.words().map(str::to_string).collect();

    rect()
        .width(Size::fill())
        .spacing(8.)
        .children(words.chunks(3).enumerate().map(|(row, words)| {
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .spacing(8.)
                .children(words.iter().enumerate().map(|(col, word)| {
                    rect()
                        .width(Size::flex(1.))
                        .horizontal()
                        .spacing(6.)
                        .padding((8., 10.))
                        .corner_radius(10.)
                        .background(colors.surface_primary)
                        .child(
                            label()
                                .font_size(12.)
                                .color(colors.text_secondary)
                                .text(format!("{}", row * 3 + col + 1)),
                        )
                        .child(label().font_weight(FontWeight::BOLD).text(word.clone()))
                }))
        }))
}

#[derive(PartialEq)]
struct ShowPhrase {
    mnemonic: Mnemonic,
    on_back: EventHandler<()>,
    on_written: EventHandler<Mnemonic>,
}

impl Component for ShowPhrase {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let mut error = use_state(|| None::<String>);
        let colors = palette();
        let mnemonic = self.mnemonic.clone();
        let skip = self.mnemonic.clone();
        let on_written = self.on_written.clone();

        rect()
            .width(Size::fill())
            .child(back_header("Recovery phrase", self.on_back.clone()))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(16.)
                    .child(
                        paragraph()
                            .width(Size::fill())
                            .color(colors.text_secondary)
                            .span("Write these 12 words down on paper, in order, and keep them somewhere safe. They are the only way to recover your funds if you lose this device."),
                    )
                    .child(banner(
                        "Anyone who sees these words can take your funds. Never share them or store them in a screenshot.",
                        NEGATIVE,
                    ))
                    .child(seed_grid(&self.mnemonic))
                    .maybe_child(error.read().clone().map(|e| banner(e, NEGATIVE)))
                    .child(
                        Button::new()
                            .expanded()
                            .width(Size::fill())
                            .filled()
                            .on_press(move |_| on_written.call(mnemonic.clone()))
                            .child("I wrote it down"),
                    )
                    .child(
                        Button::new()
                            .expanded()
                            .width(Size::fill())
                            .on_press(move |_| {
                                if let Err(e) = wallet.set_mnemonic(&skip, false) {
                                    error.set(Some(e));
                                }
                            })
                            .child("Back up later"),
                    ),
            )
    }
}

/// Asks for three random words of the phrase to make sure it was written down.
#[derive(PartialEq)]
pub struct VerifyPhrase {
    pub mnemonic: Mnemonic,
    pub on_back: EventHandler<()>,
    /// Called once the words matched and the backup was recorded.
    pub on_done: EventHandler<()>,
}

impl Component for VerifyPhrase {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let colors = palette();
        let words: Vec<String> = self.mnemonic.words().map(str::to_string).collect();
        let positions = use_hook({
            let count = words.len();
            move || {
                let mut picked = sample(&mut rand::thread_rng(), count, 3).into_vec();
                picked.sort();
                picked
            }
        });
        let inputs = [
            use_state(String::new),
            use_state(String::new),
            use_state(String::new),
        ];
        let mut error = use_state(|| None::<String>);
        let mnemonic = self.mnemonic.clone();
        let on_done = self.on_done.clone();

        let check = {
            let words = words.clone();
            let positions = positions.clone();
            move || {
                let correct = positions
                    .iter()
                    .zip(inputs.iter())
                    .all(|(i, input)| input.read().trim().to_lowercase() == words[*i]);
                if !correct {
                    error.set(Some(
                        "Some words don't match, check your paper copy.".to_string(),
                    ));
                    return;
                }
                // Saving a phrase that is already stored only marks it backed up.
                let result = match storage::load_mnemonic() {
                    Ok(Some(stored)) if stored == mnemonic => {
                        wallet.mark_backed_up();
                        Ok(())
                    }
                    _ => wallet.set_mnemonic(&mnemonic, true),
                };
                match result {
                    Ok(()) => on_done.call(()),
                    Err(e) => error.set(Some(e)),
                }
            }
        };
        let mut submit = check.clone();

        rect()
            .width(Size::fill())
            .child(back_header("Check your backup", self.on_back.clone()))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(14.)
                    .child(
                        paragraph()
                            .width(Size::fill())
                            .color(colors.text_secondary)
                            .span("Enter these words from your recovery phrase."),
                    )
                    .children(positions.iter().zip(inputs).map(|(i, value)| {
                        let mut check = check.clone();
                        rect()
                            .width(Size::fill())
                            .spacing(6.)
                            .child(label().text(format!("Word #{}", i + 1)))
                            .child(
                                Input::new(value)
                                    .width(Size::fill())
                                    .on_submit(move |_| check()),
                            )
                    }))
                    .maybe_child(error.read().clone().map(|e| banner(e, NEGATIVE)))
                    .child(
                        Button::new()
                            .expanded()
                            .width(Size::fill())
                            .filled()
                            .on_press(move |_| submit())
                            .child("Confirm"),
                    ),
            )
    }
}

#[derive(PartialEq)]
struct RestorePhrase {
    on_back: EventHandler<()>,
}

impl Component for RestorePhrase {
    fn render(&self) -> impl IntoElement {
        let wallet = use_wallet();
        let colors = palette();
        let phrase = use_state(String::new);
        let mut error = use_state(|| None::<String>);
        let network = use_settings().read().network;

        let restore = move || match storage::parse_mnemonic(&phrase.read()) {
            Ok(mnemonic) => {
                if let Err(e) = wallet.set_mnemonic(&mnemonic, true) {
                    error.set(Some(e));
                }
            }
            Err(e) => error.set(Some(e)),
        };
        let mut submit = restore;
        let mut on_submit = restore;
        let has_text = !phrase.read().trim().is_empty();

        rect()
            .width(Size::fill())
            .child(back_header("Restore wallet", self.on_back.clone()))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(14.)
                    .child(
                        paragraph()
                            .width(Size::fill())
                            .color(colors.text_secondary)
                            .span(format!("Enter your 12 or 24 word recovery phrase, separated by spaces. The wallet will look for funds on {network}.")),
                    )
                    .child(
                        Input::new(phrase)
                            .width(Size::fill())
                            .height(Size::px(120.))
                            .multiline(true)
                            .placeholder("word1 word2 word3 …")
                            .on_submit(move |_| on_submit()),
                    )
                    .maybe_child(error.read().clone().map(|e| banner(e, NEGATIVE)))
                    .child(
                        Button::new()
                            .expanded()
                            .width(Size::fill())
                            .filled()
                            .enabled(has_text)
                            .on_press(move |_| submit())
                            .child("Restore"),
                    ),
            )
    }
}
