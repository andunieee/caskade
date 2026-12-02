#[cfg(target_os = "android")]
mod android;
mod app;
mod ark;
mod cassis;
mod format;
mod frozen;
mod icons;
mod insets;
pub mod links;
mod motion;
mod onchain;
mod picture;
mod price;
#[cfg(any(target_os = "android", test))]
mod qr;
mod scan;
#[cfg(target_os = "android")]
mod scanner;
mod screens;
#[cfg(test)]
mod shots;
mod skin;
mod state;
mod storage;
mod ui;
mod vtxo_store;
mod wallet;

pub use app::app;

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(droid_app: winit::platform::android::activity::AndroidApp) {
    use freya::{
        android::AndroidPlugin,
        prelude::{LaunchConfig, WindowConfig, launch},
    };
    use freya_winit::renderer::NativeEvent;
    use winit::{event_loop::EventLoop, platform::android::EventLoopBuilderExtAndroid};

    if let Some(path) = droid_app.internal_data_path() {
        crate::storage::set_data_dir(path);
    }

    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );

    // ark-client's default `tls-native-roots` makes tonic refuse to connect when
    // rustls-native-certs finds no system certificates, and it doesn't know where Android keeps
    // them. Point it there before any thread is started. Since Android 14 the up-to-date store is
    // the updatable conscrypt APEX one; the /system one is its frozen fallback.
    if std::env::var_os("SSL_CERT_DIR").is_none() {
        // SAFETY: none of our threads exist yet, so nothing reads the environment concurrently.
        unsafe {
            std::env::set_var(
                "SSL_CERT_DIR",
                "/apex/com.android.conscrypt/cacerts:/system/etc/security/cacerts",
            )
        };
    }

    // winit builds at most one event loop per process, but Android may destroy and recreate the
    // Activity while the process lives. If that happens there is nothing to run here: return so
    // android-activity finishes the Activity, and `MainActivity.onDestroy` ends the process so the
    // next launch starts with a fresh event loop.
    let event_loop = match EventLoop::<NativeEvent>::with_user_event()
        .with_android_app(droid_app.clone())
        .build()
    {
        Ok(event_loop) => event_loop,
        Err(err) => {
            log::error!("Failed to build event loop: {err}");
            return;
        }
    };

    crate::android::install_proxy(event_loop.create_proxy());

    launch(
        LaunchConfig::new()
            .with_plugin(AndroidPlugin::new(droid_app))
            .with_window(WindowConfig::new(app))
            .with_event_loop(event_loop),
    )
}
