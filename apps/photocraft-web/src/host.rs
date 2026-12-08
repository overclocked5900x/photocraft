//! GenUju: the hosting page's channel. The page frames this build sandboxed, so it can't call into it; a small
//! script of the page's own inside the frame (GenUju's relay) turns the page's postMessage into `genuju-to-app`
//! events on the window and this module's `genuju-from-app` events back into postMessage.
//!
//! To the app (`genuju-to-app`, `detail.kind`):
//!   `host`       `{ name }`                                   the page hosts the app: its commands show
//!   `fullscreen` `{ on }`                                     the page entered or left full screen
//!   `items`      `{ items: [{ id, title, shelf, w, h, rgba }] }` thumbnails for the Assets panel and Home
//!   `open`       `{ name, bytes }`                            open these bytes as a document
//! From the app (`genuju-from-app`, `detail.kind`):
//!   `ready`, `browse { shelf }`, `open { id }`, `fullscreen`

use std::sync::PoisonError;

use photocraft_ui_egui::host_extras::{self, HostItem, HostRequest, Shelf};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;

use crate::web::Inbox;

const TO_APP: &str = "genuju-to-app";
const FROM_APP: &str = "genuju-from-app";

/// The most thumbnails the page may send, and the largest side of one: a page mistake can't fill the memory.
const MAX_ITEMS: usize = 2000;
const MAX_SIDE: usize = 512;

fn field(object: &JsValue, name: &str) -> JsValue {
    js_sys::Reflect::get(object, &JsValue::from_str(name)).unwrap_or(JsValue::UNDEFINED)
}

fn text(object: &JsValue, name: &str) -> Option<String> {
    field(object, name).as_string()
}

fn number(object: &JsValue, name: &str) -> Option<usize> {
    field(object, name).as_f64().filter(|n| n.is_finite() && *n >= 0.0).map(|n| n as usize)
}

fn bytes(object: &JsValue, name: &str) -> Option<Vec<u8>> {
    field(object, name).dyn_into::<js_sys::Uint8Array>().ok().map(|a| a.to_vec())
}

/// Listens for the page's messages. Opened files go to the inbox the app's own drops use.
pub fn listen(inbox: Inbox, ctx: egui::Context) {
    let Some(window) = web_sys::window() else { return };
    let cb = Closure::<dyn FnMut(web_sys::CustomEvent)>::new(move |e: web_sys::CustomEvent| {
        let detail = e.detail();
        match text(&detail, "kind").as_deref() {
            Some("host") => host_extras::set_host(text(&detail, "name").unwrap_or_else(|| "GenUju".to_owned())),
            Some("fullscreen") => host_extras::set_fullscreen(field(&detail, "on").as_bool().unwrap_or(false)),
            Some("items") => {
                let list = field(&detail, "items");
                let mut items = Vec::new();
                if let Ok(array) = list.dyn_into::<js_sys::Array>() {
                    for value in array.iter().take(MAX_ITEMS) {
                        let (Some(id), Some(w), Some(h), Some(rgba)) = (text(&value, "id"), number(&value, "w"), number(&value, "h"), bytes(&value, "rgba")) else {
                            continue;
                        };
                        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || rgba.len() != w * h * 4 {
                            continue;
                        }
                        let shelf = text(&value, "shelf").and_then(|k| Shelf::from_key(&k)).unwrap_or_default();
                        items.push(HostItem { id, title: text(&value, "title").unwrap_or_default(), shelf, size: [w, h], rgba });
                    }
                }
                host_extras::set_items(items);
            }
            Some("open") => {
                if let (Some(name), Some(data)) = (text(&detail, "name"), bytes(&detail, "bytes")) {
                    inbox.lock().unwrap_or_else(PoisonError::into_inner).push((name, data));
                }
            }
            _ => {}
        }
        ctx.request_repaint();
    });
    if window.add_event_listener_with_callback(TO_APP, cb.as_ref().unchecked_ref()).is_ok() {
        cb.forget();
    }
}

/// Tells the page something, as a `genuju-from-app` event its relay forwards.
fn post(kind: &str, extra: &[(&str, &str)]) {
    let Some(window) = web_sys::window() else { return };
    let detail = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&detail, &JsValue::from_str("kind"), &JsValue::from_str(kind));
    for (k, v) in extra {
        let _ = js_sys::Reflect::set(&detail, &JsValue::from_str(k), &JsValue::from_str(v));
    }
    let init = web_sys::CustomEventInit::new();
    init.set_detail(&detail);
    if let Ok(event) = web_sys::CustomEvent::new_with_event_init_dict(FROM_APP, &init) {
        let _ = window.dispatch_event(&event);
    }
}

thread_local! {
    static ANNOUNCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Once per frame: says once that the app is running (the page then sends its messages), and passes on the app's
/// requests made since the last frame.
pub fn frame() {
    if !ANNOUNCED.with(|a| a.replace(true)) {
        post("ready", &[]);
    }
    for request in host_extras::take_requests() {
        match request {
            HostRequest::Browse(shelf) => post("browse", &[("shelf", shelf.key())]),
            HostRequest::Open(id) => post("open", &[("id", &id)]),
            HostRequest::Fullscreen => post("fullscreen", &[]),
        }
    }
}
