//! macOS opens a `cop://` link with a "get URL" Apple Event to the app, whether it is starting or
//! already runs, never with an argument.

use objc2::{AnyThread, define_class, msg_send, rc::Retained, sel};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSObject, NSString};

/// `kInternetEventClass` and `kAEGetURL`, which are the same code.
const GET_URL: u32 = u32::from_be_bytes(*b"GURL");
/// `keyDirectObject`: the event's URL.
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CaskadeLinkHandler"]
    struct LinkHandler;

    impl LinkHandler {
        #[unsafe(method(handleGetURLEvent:withReplyEvent:))]
        fn handle_get_url(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let url: Option<Retained<NSAppleEventDescriptor>> =
                unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] };
            let link: Option<Retained<NSString>> = url.and_then(|url| url.stringValue());
            if let Some(link) = link {
                super::deliver(link.to_string());
            }
        }
    }
);

/// Takes the links macOS opens the app with from now on, those it starts with included: call it
/// before the event loop starts.
pub fn install() {
    let handler: Retained<LinkHandler> = unsafe { msg_send![LinkHandler::alloc(), init] };
    let manager = NSAppleEventManager::sharedAppleEventManager();
    unsafe {
        let _: () = msg_send![
            &manager,
            setEventHandler: &*handler,
            andSelector: sel!(handleGetURLEvent:withReplyEvent:),
            forEventClass: GET_URL,
            andEventID: GET_URL,
        ];
    }
    // The manager does not retain its handlers, and this one serves as long as the app runs.
    std::mem::forget(handler);
}
