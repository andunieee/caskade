//! The icon a server publishes in its metadata.
//!
//! A `data:` URL, base64 or percent-encoded, is decoded as it is; an SVG is drawn as an SVG. A
//! remote one is fetched once per run, with a hard size cap: the URL comes from the merchant, so
//! it must not be able to make the wallet download something enormous. What was fetched is kept
//! in memory for the rest of the run; failures are not, so a later screen can try again.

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
            Some(bytes) => {
                let size = Size::px(self.size);
                let viewer = if is_svg(&bytes) {
                    SvgViewer::new(bytes)
                        .show_loader(false)
                        .width(size.clone())
                        .height(size)
                        .into_element()
                } else {
                    ImageViewer::new(bytes)
                        .width(size.clone())
                        .height(size)
                        .into_element()
                };
                rect()
                    .width(Size::px(self.size))
                    .height(Size::px(self.size))
                    .corner_radius(self.size / 3.6)
                    .overflow(Overflow::Clip)
                    .child(viewer)
                    .into_element()
            }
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
    if !meta.starts_with("image/") {
        return None;
    }
    if meta.ends_with(";base64") {
        // Refuse a huge payload before allocating its decoded form.
        if data.len() > MAX_ICON_BYTES.div_ceil(3) * 4 {
            return None;
        }
        return base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()
            .filter(|bytes| bytes.len() <= MAX_ICON_BYTES)
            .map(Bytes::from);
    }
    // A percent-encoded payload (`data:image/svg+xml,%3Csvg…`): its decoded form is never longer
    // than the encoded one.
    if data.len() > MAX_ICON_BYTES {
        return None;
    }
    let bytes = percent_decode(data)?;
    (bytes.len() <= MAX_ICON_BYTES).then(|| Bytes::from(bytes))
}

/// Decodes the `%XX` escapes of a `data:` URL. A `+` stays a `+`: it does not stand for a space
/// here.
fn percent_decode(data: &str) -> Option<Vec<u8>> {
    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }

    let data = data.as_bytes();
    let mut bytes = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'%' {
            let high = hex(*data.get(i + 1)?)?;
            let low = hex(*data.get(i + 2)?)?;
            bytes.push(high << 4 | low);
            i += 3;
        } else {
            bytes.push(data[i]);
            i += 1;
        }
    }
    Some(bytes)
}

/// Whether these bytes are an SVG, which [`ImageViewer`] cannot decode but [`SvgViewer`] can.
fn is_svg(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let start = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let head = &bytes[start..];
    head.starts_with(b"<")
        && (head.windows(4).take(1024).any(|window| window == b"<svg")
            || head.starts_with(b"<?xml")
            || head.starts_with(b"<!--")
            || head.starts_with(b"<!DOCTYPE svg"))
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
        assert_eq!(decode_data_url("data:text/plain,praline"), None);
        assert_eq!(decode_data_url("data:image/png;base64,not base64"), None);
    }

    #[test]
    fn decodes_percent_encoded_images() {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"4\"/></svg>";
        let encoded: String = svg
            .bytes()
            .map(|byte| {
                if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                    (byte as char).to_string()
                } else {
                    format!("%{byte:02X}")
                }
            })
            .collect();
        let icon = format!("data:image/svg+xml,{encoded}");
        assert_eq!(decode_data_url(&icon), Some(Bytes::from(svg)));
        assert!(is_svg(&decode_data_url(&icon).unwrap()));
    }

    #[test]
    fn tells_svgs_from_raster_images() {
        assert!(is_svg(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"));
        assert!(is_svg(b" \n<?xml version=\"1.0\"?><svg/>"));
        assert!(!is_svg(b"\x89PNG\r\n\x1a\n"));
        assert!(!is_svg(b"praline"));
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
