//! Window insets reported by the platform.
//!
//! On Android the window is edge-to-edge (enforced for `targetSdk 35+`), so the
//! UI itself has to keep its content clear of the system bars. `MainActivity`
//! reports the current insets through JNI and they are applied as padding on
//! the root element.

/// Insets, in logical pixels, reserved for system bars and display cutouts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    /// Whether the soft keyboard is open. `bottom` already makes room for it.
    pub keyboard: bool,
}

#[cfg(not(target_os = "android"))]
pub fn use_insets() -> Insets {
    Insets::default()
}

#[cfg(target_os = "android")]
mod platform {
    use std::{
        cell::{Cell, RefCell},
        ffi::c_void,
        sync::atomic::{AtomicBool, AtomicU32, Ordering},
    };

    use freya::prelude::{
        AccessibilityFocusStrategy, AccessibilityId, Platform, PlatformWindow, State, UserEvent,
        WritableUtils, use_hook, use_state,
    };
    use freya_winit::integration::is_ime_role;

    use super::Insets;

    static LEFT: AtomicU32 = AtomicU32::new(0);
    static TOP: AtomicU32 = AtomicU32::new(0);
    static RIGHT: AtomicU32 = AtomicU32::new(0);
    static BOTTOM: AtomicU32 = AtomicU32::new(0);
    static KEYBOARD: AtomicBool = AtomicBool::new(false);

    /// Freya's root node, `ACCESSIBILITY_ROOT_ID`: focusing it leaves nothing focused.
    const ROOT: AccessibilityId = AccessibilityId(0);

    thread_local! {
        static STATE: Cell<Option<State<Insets>>> = const { Cell::new(None) };
        static WINDOW: RefCell<Option<PlatformWindow>> = const { RefCell::new(None) };
    }

    pub fn use_insets() -> Insets {
        let state = use_state(Insets::current);
        STATE.with(|cell| cell.set(Some(state)));
        use_hook(|| WINDOW.set(Some(Platform::get().current_window())));
        *state.read()
    }

    /// Takes the focus off the text input, if one has it.
    ///
    /// Android closes the keyboard by itself, on back, and the input keeps the focus. Freya asks
    /// for the keyboard at every update while an input is focused, so it would come back again.
    fn release_text_focus() {
        WINDOW.with_borrow(|window| {
            let Some(window) = window else {
                return;
            };
            if is_ime_role(window.focused_accessibility_node.peek().role()) {
                window.send(UserEvent::FocusAccessibilityNode(
                    AccessibilityFocusStrategy::Node(ROOT),
                ));
            }
        });
    }

    impl Insets {
        fn current() -> Self {
            Self {
                left: f32::from_bits(LEFT.load(Ordering::Relaxed)),
                top: f32::from_bits(TOP.load(Ordering::Relaxed)),
                right: f32::from_bits(RIGHT.load(Ordering::Relaxed)),
                bottom: f32::from_bits(BOTTOM.load(Ordering::Relaxed)),
                keyboard: KEYBOARD.load(Ordering::Relaxed),
            }
        }
    }

    fn store(insets: Insets) {
        LEFT.store(insets.left.to_bits(), Ordering::Relaxed);
        TOP.store(insets.top.to_bits(), Ordering::Relaxed);
        RIGHT.store(insets.right.to_bits(), Ordering::Relaxed);
        BOTTOM.store(insets.bottom.to_bits(), Ordering::Relaxed);
        KEYBOARD.store(insets.keyboard, Ordering::Relaxed);
    }

    /// Called from `MainActivity` on the Java main thread whenever the window
    /// insets change. The values are in logical pixels already.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_caskade_wallet_MainActivity_nativeSetInsets(
        _env: *mut c_void,
        _this: *mut c_void,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        keyboard: u8,
    ) {
        let insets = Insets {
            left,
            top,
            right,
            bottom,
            keyboard: keyboard != 0,
        };
        let closed = KEYBOARD.load(Ordering::Relaxed) && !insets.keyboard;
        store(insets);

        // Freya state is single threaded, so hop onto the renderer thread
        // before applying the new insets.
        crate::android::post_to_ui(move |_| {
            STATE.with(|cell| {
                if let Some(mut state) = cell.get() {
                    state.set(insets);
                }
            });
            if closed {
                release_text_focus();
            }
        });
    }
}

#[cfg(target_os = "android")]
pub use platform::use_insets;
