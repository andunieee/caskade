use freya::prelude::{LaunchConfig, WindowConfig, launch};

fn main() {
    env_logger::init();
    // Opened with a `cop://` link while the app already runs: the running app opens it.
    let link = caskade::links::link_in(std::env::args().skip(1));
    if link.as_deref().is_some_and(caskade::links::forward) {
        return;
    }
    caskade::links::listen();
    if let Some(link) = link {
        caskade::links::deliver(link);
    }
    #[cfg(target_os = "macos")]
    caskade::links::macos::install();
    let (title, app_id) = if cfg!(feature = "mainnet") {
        ("Caskade", "dev.caskade.wallet")
    } else if cfg!(feature = "regtest") {
        ("Caskade Regtest", "dev.caskade.wallet.regtest")
    } else {
        ("Caskade Mutinynet", "dev.caskade.wallet.mutinynet")
    };
    launch(
        LaunchConfig::new().with_window(
            WindowConfig::new(caskade::app)
                .with_title(title)
                .with_app_id(app_id)
                .with_size(420., 820.)
                .with_icon(LaunchConfig::window_icon(include_bytes!(
                    "../packaging/icons/256.png"
                ))),
        ),
    )
}
