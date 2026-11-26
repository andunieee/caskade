use freya::prelude::{LaunchConfig, WindowConfig, launch};

fn main() {
    env_logger::init();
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
