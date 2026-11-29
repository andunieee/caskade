//! Android QR scanning, drawn by the app.
//!
//! While a [`CameraFeed`](crate::scan::CameraFeed) is on screen, `MainActivity` runs CameraX and
//! hands each frame to `nativeOnCameraFrame`. The frame is turned upright and shown, and a decoder
//! thread looks for a QR code in the latest one. The contents of the first code found go to the UI
//! as a `State<Option<String>>`, and the camera pauses. If the code leads nowhere, the screen calls
//! [`resume`] to start scanning again.

use std::{
    cell::Cell,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
};

use freya::{
    elements::image::ImageHandle,
    engine::prelude::AlphaType,
    prelude::{Bytes, State, WritableUtils, use_state},
};
use jni::{
    EnvUnowned, jni_str,
    objects::{JByteBuffer, JObject, JString},
};

use crate::{
    android::{call_activity, post_to_ui},
    qr::{Frame, Luma, decode, upright},
};

/// A scanned code the UI has not taken yet, for a screen that mounts after it was found.
static PENDING: Mutex<Option<String>> = Mutex::new(None);
/// The latest upright frame, waiting to be shown.
static FRAME: Mutex<Option<Frame>> = Mutex::new(None);
/// Whether a callback to show [`FRAME`] is already on its way to the UI.
static FRAME_POSTED: AtomicBool = AtomicBool::new(false);
/// Whether a code was found since the camera was started: later frames are ignored.
static FOUND: AtomicBool = AtomicBool::new(false);
/// The last code delivered. It is ignored until a frame without a code shows it has left the
/// view, so a code that led nowhere is not handled over and over.
static LAST: Mutex<Option<String>> = Mutex::new(None);
/// Frames for the decoder thread. It holds one: when it is busy, newer frames skip decoding.
static DECODER: OnceLock<SyncSender<Luma>> = OnceLock::new();

thread_local! {
    static RESULT: Cell<Option<State<Option<String>>>> = const { Cell::new(None) };
    static PREVIEW: Cell<Option<Preview>> = const { Cell::new(None) };
}

/// What the camera shows, for the feed on screen.
#[derive(Clone, Copy, PartialEq)]
pub struct Preview {
    pub frame: State<Option<ImageHandle>>,
    pub error: State<Option<String>>,
}

/// Returns the state that receives scanned QR contents, if any.
pub fn use_scan_result() -> State<Option<String>> {
    let state = use_state(|| PENDING.lock().unwrap().take());
    RESULT.with(|cell| cell.set(Some(state)));
    state
}

/// Shows the camera in `preview` and starts it.
pub fn start(preview: Preview) {
    PREVIEW.with(|cell| cell.set(Some(preview)));
    FOUND.store(false, Ordering::SeqCst);
    LAST.lock().unwrap().take();
    call_activity(jni_str!("startCamera"));
}

/// Starts the camera again after a scanned code led nowhere, if it is still shown.
pub fn resume() {
    if PREVIEW.with(Cell::get).is_some() {
        FOUND.store(false, Ordering::SeqCst);
        call_activity(jni_str!("startCamera"));
    }
}

/// Stops the camera but keeps the preview it is shown in, so [`resume`] can start it again.
fn pause() {
    call_activity(jni_str!("stopCamera"));
}

/// Stops the camera and forgets the preview it was shown in.
fn stop() {
    PREVIEW.with(|cell| cell.set(None));
    pause();
}

/// Stops the camera if it is still shown in `preview`, and not in a preview that came after it.
pub fn stop_for(preview: Preview) {
    if PREVIEW.with(Cell::get) == Some(preview) {
        stop();
    }
}

fn deliver(contents: String) {
    *PENDING.lock().unwrap() = Some(contents.clone());

    post_to_ui(move |_| {
        pause();
        RESULT.with(|cell| {
            if let Some(mut state) = cell.get() {
                PENDING.lock().unwrap().take();
                state.set(Some(contents));
            }
        });
    });
}

fn show(frame: Frame) {
    *FRAME.lock().unwrap() = Some(frame);
    if FRAME_POSTED.swap(true, Ordering::SeqCst) {
        return;
    }
    post_to_ui(|_| {
        FRAME_POSTED.store(false, Ordering::SeqCst);
        let Some(Frame {
            width,
            height,
            rgba,
        }) = FRAME.lock().unwrap().take()
        else {
            return;
        };
        let Some(mut preview) = PREVIEW.with(Cell::get) else {
            return;
        };
        if let Some(handle) =
            ImageHandle::from_rgba(width, height, Bytes::from(rgba), AlphaType::Opaque)
        {
            preview.frame.set(Some(handle));
        }
    });
}

fn decoder() -> &'static SyncSender<Luma> {
    DECODER.get_or_init(|| {
        let (sender, frames) = sync_channel(1);
        std::thread::Builder::new()
            .name("qr-decoder".into())
            .spawn(move || decode_frames(frames))
            .expect("spawn the QR decoder");
        sender
    })
}

fn decode_frames(frames: Receiver<Luma>) {
    for luma in frames {
        if FOUND.load(Ordering::SeqCst) {
            continue;
        }
        match decode(&luma) {
            Some(contents) => {
                // The same code is still in view after it was handled: wait until it leaves.
                if LAST.lock().unwrap().as_deref() == Some(contents.as_str()) {
                    continue;
                }
                *LAST.lock().unwrap() = Some(contents.clone());
                if !FOUND.swap(true, Ordering::SeqCst) {
                    deliver(contents);
                }
            }
            // Nothing in view, so the last code has left it and can be scanned again.
            None => {
                LAST.lock().unwrap().take();
            }
        }
    }
}

/// Called by `MainActivity` with each camera frame, on its camera thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_caskade_wallet_MainActivity_nativeOnCameraFrame(
    mut unowned_env: EnvUnowned<'_>,
    _this: JObject<'_>,
    buffer: JByteBuffer<'_>,
    width: i32,
    height: i32,
    row_stride: i32,
    rotation: i32,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        if FOUND.load(Ordering::SeqCst) {
            return Ok(());
        }
        let (Ok(width), Ok(height), Ok(stride)) = (
            usize::try_from(width),
            usize::try_from(height),
            usize::try_from(row_stride),
        ) else {
            return Ok(());
        };
        let address = env.get_direct_buffer_address(&buffer)?;
        let capacity = env.get_direct_buffer_capacity(&buffer)?;
        if width == 0
            || height == 0
            || stride < width * 4
            || capacity < stride * (height - 1) + width * 4
        {
            return Ok(());
        }
        // SAFETY: the buffer is the frame's plane, which CameraX keeps until the analyzer returns.
        let src = unsafe { std::slice::from_raw_parts(address, capacity) };
        let (frame, luma) = upright(src, width, height, stride, rotation.rem_euclid(360) as u32);
        show(frame);
        if let Err(TrySendError::Disconnected(_)) = decoder().try_send(luma) {
            log::warn!("the QR decoder stopped");
        }
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// Called by `MainActivity` when the camera cannot be used.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_caskade_wallet_MainActivity_nativeOnCameraError(
    mut unowned_env: EnvUnowned<'_>,
    _this: JObject<'_>,
    message: JString<'_>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let message = message.try_to_string(env)?;
        post_to_ui(move |_| {
            if let Some(mut preview) = PREVIEW.with(Cell::get) {
                preview.error.set(Some(message));
            }
        });
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}
