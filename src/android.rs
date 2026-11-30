//! Bridge from Kotlin callbacks to the Freya renderer thread.

use std::sync::{Mutex, OnceLock};

use freya::prelude::{
    Code, GlobalContexts, Key, LaunchProxy, Modifiers, NamedKey, Platform, RendererContext,
    use_side_effect,
};
use freya_core::integration::{ImeEventName, KeyboardEventName, PlatformEvent};
use freya_winit::renderer::{NativeEvent, NativeWindowEvent, NativeWindowEventAction};
use futures::channel::oneshot;
use jni::{
    EnvUnowned, JavaVM, jni_sig, jni_str,
    objects::{JByteArray, JObject, JString},
    strings::JNIStr,
    sys::jint,
};
use winit::{
    event_loop::EventLoopProxy, platform::android::activity::AndroidApp, window::WindowId,
};

static PROXY: OnceLock<EventLoopProxy<NativeEvent>> = OnceLock::new();
/// Where the picture the user picks goes, while the picker is open.
static PICKED: Mutex<Option<oneshot::Sender<Option<Vec<u8>>>>> = Mutex::new(None);

pub fn install_proxy(proxy: EventLoopProxy<NativeEvent>) {
    let _ = PROXY.set(proxy);
}

/// Runs `callback` on the renderer thread, where Freya state can be mutated.
pub fn post_to_ui(callback: impl FnOnce(&mut RendererContext) + 'static) {
    if let Some(proxy) = PROXY.get() {
        let _ = LaunchProxy(proxy.clone()).post_callback(callback);
    }
}

/// Calls the `()V` method `method` of `MainActivity`.
pub fn call_activity(method: &'static JNIStr) {
    let Some(app) = GlobalContexts::get().try_get_context::<AndroidApp>() else {
        return;
    };
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut _) };
    let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr() as *mut _) };
        env.call_method(&activity, method, jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// Opens the system's picker for an image, and gives the bytes of the one chosen, `None` if the
/// user cancels. A picker opened again answers in place of the first.
pub async fn pick_image() -> Option<Vec<u8>> {
    let (sender, receiver) = oneshot::channel();
    *PICKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(sender);
    call_activity(jni_str!("pickImage"));
    receiver.await.ok().flatten()
}

/// Called by `MainActivity` with the picked image, empty when none was.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_caskade_wallet_MainActivity_nativeOnImagePicked(
    mut unowned_env: EnvUnowned<'_>,
    _this: JObject<'_>,
    bytes: JByteArray<'_>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let bytes = env.convert_byte_array(&bytes)?;
        let picked = (!bytes.is_empty()).then_some(bytes);
        post_to_ui(move |_| {
            if let Some(sender) = PICKED.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = sender.send(picked);
            }
        });
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// Hands `events` to the focused node, the way winit hands over what an IME types.
fn send_platform_events(events: impl IntoIterator<Item = PlatformEvent>) {
    let Some(proxy) = PROXY.get() else {
        return;
    };
    for event in events {
        let _ = proxy.send_event(NativeEvent::Window(NativeWindowEvent {
            // Android has a single window, and winit gives it this id.
            window_id: WindowId::dummy(),
            action: NativeWindowEventAction::PlatformEvent(event),
        }));
    }
}

fn preedit(text: String) -> PlatformEvent {
    PlatformEvent::ImePreedit {
        name: ImeEventName::Preedit,
        text,
        cursor: None,
    }
}

fn key_down(key: Key) -> PlatformEvent {
    PlatformEvent::Keyboard {
        name: KeyboardEventName::KeyDown,
        key,
        code: Code::Unidentified,
        modifiers: Modifiers::empty(),
    }
}

/// Gives the soft keyboard an empty text whenever another node takes the focus, so it does not
/// suggest from, or delete, what was typed in another input.
pub fn use_text_input() {
    use_side_effect(|| {
        let _ = Platform::get()
            .current_window()
            .focused_accessibility_id
            .read();
        call_activity(jni_str!("restartTextInput"));
    });
}

/// Called by `TextInputView` with the text the keyboard is composing, shown in the input until it
/// is committed.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_caskade_wallet_TextInputView_nativeOnPreedit(
    mut unowned_env: EnvUnowned<'_>,
    _this: JObject<'_>,
    text: JString<'_>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        send_platform_events([preedit(text.try_to_string(env)?)]);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// Called by `TextInputView` with the text the keyboard commits, in place of what it composed.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_caskade_wallet_TextInputView_nativeOnCommit(
    mut unowned_env: EnvUnowned<'_>,
    _this: JObject<'_>,
    text: JString<'_>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let text = text.try_to_string(env)?;
        send_platform_events([preedit(String::new()), key_down(Key::Character(text))]);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// Called by `TextInputView` when the keyboard deletes `count` characters before the cursor.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_caskade_wallet_TextInputView_nativeOnDelete(
    _env: EnvUnowned<'_>,
    _this: JObject<'_>,
    count: jint,
) {
    send_platform_events((0..count).map(|_| key_down(Key::Named(NamedKey::Backspace))));
}

/// Called by `MainActivity` with the `cop://` link it was opened with.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_caskade_wallet_MainActivity_nativeOnOpenLink(
    mut unowned_env: EnvUnowned<'_>,
    _this: JObject<'_>,
    link: JString<'_>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        crate::links::deliver(link.try_to_string(env)?);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}
