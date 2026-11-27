//! Bridge from Kotlin callbacks to the Freya renderer thread.

use std::sync::{Mutex, OnceLock};

use freya::prelude::{GlobalContexts, LaunchProxy, RendererContext};
use freya_winit::renderer::NativeEvent;
use futures::channel::oneshot;
use jni::{
    EnvUnowned, JavaVM, jni_sig, jni_str,
    objects::{JByteArray, JObject},
    strings::JNIStr,
};
use winit::{event_loop::EventLoopProxy, platform::android::activity::AndroidApp};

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
