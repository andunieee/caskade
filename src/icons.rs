//! The icon a server publishes in its metadata.
//!
//! A `data:` URL is decoded as it is. A remote one is fetched once per run, with a hard size cap:
//! the URL comes from the merchant, so it must not be able to make the wallet download something
//! enormous. What was fetched is kept in memory for the rest of the run; failures are not, so a
//! later screen can try again.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use base64::Engine;
use freya::{icons::lucide, prelude::*};
use futures::StreamExt;

use crate::{
    ark::on_runtime,
    ui::{ACCENT, icon_badge},
};

/// The most bytes an icon may take, encoded or decoded.
const MAX_ICON_BYTES: usize = 256 * 1024;
/// How many fetched remote icons are kept for the run. `KnownUri` keeps at most 50 URIs, so this
/// is enough for the Pay screen; an icon no longer cached is fetched again when shown.
const MAX_CACHED_ICONS: usize = 64;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// The remote icons already fetched, by URL.
static FETCHED: LazyLock<Mutex<HashMap<String, Bytes>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The icon a server gave, or a badge while it is not available.
pub fn server_icon(icon: Option<&str>, size: f32) -> Element {
    ServerIcon {
        icon: icon.map(str::to_string),
        size,
    }
    .into_element()
}

#[derive(PartialEq)]
struct ServerIcon {
    icon: Option<String>,
    size: f32,
}

impl Component for ServerIcon {
    fn render(&self) -> impl IntoElement {
        let initial = self.icon.clone();
        let mut image = use_state(move || initial.as_deref().and_then(ready_icon));
        let icon = self.icon.clone();
        use_side_effect_with_deps(&icon, move |icon| {
            let ready = icon.as_deref().and_then(ready_icon);
            image.set(ready);
            let Some(url) = icon.as_deref().filter(|icon| is_remote(icon)) else {
                return;
            };
            if image.peek().is_some() {
                return;
            }
            let url = url.to_string();
            let mut image = image;
            spawn(async move {
                if let Some(bytes) = fetch(&url).await {
                    remember(&url, &bytes);
                    image.set(Some(bytes));
                }
            });
        });

        match image.read().clone() {
            Some(bytes) => rect()
                .width(Size::px(self.size))
                .height(Size::px(self.size))
                .corner_radius(self.size / 3.6)
                .overflow(Overflow::Clip)
                .child(
                    ImageViewer::new(bytes)
                        .width(Size::px(self.size))
                        .height(Size::px(self.size)),
                )
                .into_element(),
            None => {
                icon_badge(lucide::store(), self.size, ACCENT, ACCENT.with_a(36)).into_element()
            }
        }
    }
}

/// The bytes of `icon` if they are ready without the network: an inline image, or one already
/// fetched.
fn ready_icon(icon: &str) -> Option<Bytes> {
    decode_data_url(icon).or_else(|| fetched(icon))
}

fn decode_data_url(icon: &str) -> Option<Bytes> {
    let (meta, data) = icon.strip_prefix("data:")?.split_once(',')?;
    if !meta.starts_with("image/") || !meta.ends_with(";base64") {
        return None;
    }
    // Refuse a huge payload before allocating its decoded form.
    if data.len() > MAX_ICON_BYTES.div_ceil(3) * 4 {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()
        .filter(|bytes| bytes.len() <= MAX_ICON_BYTES)
        .map(Bytes::from)
}

fn is_remote(icon: &str) -> bool {
    icon.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    })
}

fn fetched(url: &str) -> Option<Bytes> {
    FETCHED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(url)
        .cloned()
}

fn remember(url: &str, bytes: &Bytes) {
    let mut fetched = FETCHED.lock().unwrap_or_else(|e| e.into_inner());
    if fetched.len() < MAX_CACHED_ICONS {
        fetched.insert(url.to_string(), bytes.clone());
    }
}

/// Downloads `url`, giving up as soon as it is clearly over [`MAX_ICON_BYTES`].
async fn fetch(url: &str) -> Option<Bytes> {
    let url = url.to_string();
    on_runtime(async move {
        let response = reqwest::Client::new()
            .get(&url)
            .timeout(FETCH_TIMEOUT)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        if response
            .content_length()
            .is_some_and(|length| length > MAX_ICON_BYTES as u64)
        {
            return None;
        }
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.ok()?;
            if bytes.len() + chunk.len() > MAX_ICON_BYTES {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        Some(Bytes::from(bytes))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_url(bytes: &[u8]) -> String {
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    }

    #[test]
    fn decodes_inline_images() {
        assert_eq!(
            decode_data_url(&data_url(b"praline")),
            Some(Bytes::from("praline"))
        );
    }

    #[test]
    fn refuses_what_is_not_an_inline_image() {
        assert_eq!(decode_data_url("https://example.com/icon.png"), None);
        assert_eq!(decode_data_url("data:text/plain;base64,cHJhbGluZQ=="), None);
        assert_eq!(decode_data_url("data:image/png,praline"), None);
        assert_eq!(decode_data_url("data:image/png;base64,not base64"), None);
    }

    #[test]
    fn refuses_oversized_inline_images() {
        let at_limit = data_url(&vec![0; MAX_ICON_BYTES]);
        assert!(decode_data_url(&at_limit).is_some());
        let over_limit = data_url(&vec![0; MAX_ICON_BYTES + 1]);
        assert_eq!(decode_data_url(&over_limit), None);
    }

    #[test]
    fn only_http_urls_are_remote() {
        assert!(is_remote("https://example.com/icon.png"));
        assert!(is_remote("HTTP://example.com/icon.png"));
        assert!(!is_remote("data:image/png;base64,cHJhbGluZQ=="));
        assert!(!is_remote("file:///tmp/icon.png"));
    }
}
