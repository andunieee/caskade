//! Motion: what eases in as it shows, gives under a press, pops when it lands or pulses while
//! something is under way. Tests draw everything settled, so screenshots never catch anything
//! halfway.

use freya::{animation::*, prelude::*};

/// Whether anything moves at all.
const ANIMATE: bool = !cfg!(test);

/// Runs an animation as it is created, or skips to its end when nothing moves.
pub fn on_creation() -> OnCreation {
    if ANIMATE {
        OnCreation::Run
    } else {
        OnCreation::Finish
    }
}

/// Cubic ease out over `0..=1`.
fn ease_out(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}

/// `content` fading in as it slides `rise` pixels up into place, `delay` ms after it mounts. A
/// negative `rise` drops it down instead.
#[derive(PartialEq)]
pub struct Appear {
    content: Element,
    delay: u64,
    rise: f32,
    duration: u64,
    expanded: bool,
    key: DiffKey,
}

impl Appear {
    pub fn new(content: impl Into<Element>) -> Self {
        Self {
            content: content.into(),
            delay: 0,
            rise: 8.,
            duration: 280,
            expanded: false,
            key: DiffKey::None,
        }
    }

    pub fn delay(mut self, ms: u64) -> Self {
        self.delay = ms;
        self
    }

    pub fn rise(mut self, px: f32) -> Self {
        self.rise = px;
        self
    }

    pub fn duration(mut self, ms: u64) -> Self {
        self.duration = ms;
        self
    }

    /// Fills the parent both ways, for whole pages.
    pub fn expanded(mut self) -> Self {
        self.expanded = true;
        self
    }
}

impl KeyExt for Appear {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for Appear {
    fn render(&self) -> impl IntoElement {
        let total = self.delay + self.duration;
        let animation = use_animation(move |conf| {
            conf.on_creation(on_creation());
            AnimNum::new(0., total as f32).time(total)
        });
        let t = ease_out((animation.get().value() - self.delay as f32) / self.duration as f32);
        rect()
            .width(Size::fill())
            .maybe(self.expanded, |el| el.height(Size::fill()))
            // Settled, it draws as if it was not there.
            .maybe(t < 1., |el| el.opacity(t).offset_y((1. - t) * self.rise))
            .child(self.content.clone())
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// `content` popping into place when it mounts, overshooting a little.
#[derive(PartialEq)]
pub struct Pop(pub Element);

impl Component for Pop {
    fn render(&self) -> impl IntoElement {
        let animation = use_animation(|conf| {
            conf.on_creation(on_creation());
            AnimNum::new(0., 1.)
                .time(480)
                .ease(Ease::Out)
                .function(Function::Back)
        });
        let t = animation.get().value();
        rect()
            .maybe(t != 1., |el| {
                el.scale(0.4 + 0.6 * t).opacity(t.clamp(0., 1.))
            })
            .child(self.0.clone())
    }
}

/// `content`, a circle `size` across, sending out rings of `color` that grow `reach` pixels past
/// its edge as they fade: something is under way.
#[derive(PartialEq)]
pub struct Pulse {
    pub content: Element,
    pub size: f32,
    pub reach: f32,
    pub color: Color,
}

impl Component for Pulse {
    fn render(&self) -> impl IntoElement {
        let animation = use_animation(|conf| {
            conf.on_creation(on_creation());
            conf.on_finish(OnFinish::restart_with_delay(
                std::time::Duration::from_millis(400),
            ));
            AnimNum::new(0., 1.)
                .time(1400)
                .ease(Ease::Out)
                .function(Function::Cubic)
        });
        let t = animation.get().value();
        rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .child(
                rect()
                    .position(Position::new_absolute())
                    .width(Size::px(self.size))
                    .height(Size::px(self.size))
                    .corner_radius(self.size / 2.)
                    .background(self.color)
                    .scale(1. + 2. * self.reach * t / self.size)
                    .opacity(0.55 * (1. - t)),
            )
            .child(self.content.clone())
    }
}

/// Makes an element give a little under a press, and spring back when it is let go.
pub struct Press {
    animation: UseAnimation<AnimNum>,
    pressed: State<bool>,
}

pub fn use_press() -> Press {
    let animation = use_animation(|_| {
        AnimNum::new(1., 0.95)
            .time(110)
            .ease(Ease::Out)
            .function(Function::Quad)
    });
    let pressed = use_state(|| false);
    Press { animation, pressed }
}

impl Press {
    pub fn apply(&self, el: Rect) -> Rect {
        let (mut down, mut up) = (self.animation, self.animation);
        let mut pressed = self.pressed;
        let scale = self.animation.get().value();
        el.maybe(scale < 1., |el| el.scale(scale))
            .on_pointer_down(move |_| {
                if ANIMATE {
                    pressed.set(true);
                    down.start();
                }
            })
            .on_global_pointer_up(move |_| {
                if *pressed.peek() {
                    pressed.set(false);
                    up.reverse();
                }
            })
    }
}
