//! GenUju: the hosting page's channel. The page frames this build sandboxed, so it can't call into it; a small
//! script of the page's own inside the frame (GenUju's relay) turns the page's postMessage into `genuju-to-app`
//! events on the window and this module's `genuju-from-app` events back into postMessage.
//!
//! To the app (`genuju-to-app`, `detail.kind`):
//!   `host`       `{ name }`                                   the page hosts the app: its commands show
//!   `fullscreen` `{ on }`                                     the page entered or left full screen
//!   `items`      `{ items: [{ id, title, shelf, w, h, rgba }] }` thumbnails for the Assets panel and Home
//!   `open`       `{ name, bytes, asset?, element? }`          open these bytes as a document (from that asset)
//!   `elements`   `{ elements: [{ id, name }] }`               the Elements File › Save to GenUju offers
//!   `saved`      `{ key, ok, error? }`                        a `save` was stored (or failed)
//!   `opening`    `{ id, fraction? }`                          a picture is opening (`fraction` downloaded); `id` null: done
//!   `leave`      `{ to: "host" | "computer" }`                the page is being left: save the unsaved work so
//!   `ask`        `{ id, method, params, bytes? }`           a control request (`host_control.rs`, `control.rs`): params as JSON text
//! From the app (`genuju-from-app`, `detail.kind`):
//!   `ready`, `browse { shelf }`, `open { id }`, `refresh` (send `items` again), `fullscreen`,
//!   `save { key, name, mime, bytes, element?, newElement?, elementKind?, source? }`, `unsaved { on }`, `left { ok }`,
//!   `answer { id, reply }` (to an `ask`: `{ ok, result | error }` as JSON text)

use std::cell::RefCell;
use std::sync::PoisonError;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use photocraft_ui_egui::host_extras::{self, HostItem, HostRequest, Shelf};
use photocraft_ui_egui::{ControlRequest, host_control};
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
                        let (Some(id), Some(w), Some(h), Some(rgba)) = (text(&value, "id"), number(&value, "w"), number(&value, "h"), bytes(&value, "rgba"))
                        else {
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
                    host_extras::expect_source(&name, text(&detail, "asset"), text(&detail, "element"));
                    inbox.lock().unwrap_or_else(PoisonError::into_inner).push((name, data));
                }
            }
            Some("elements") => {
                let mut list = Vec::new();
                if let Ok(array) = field(&detail, "elements").dyn_into::<js_sys::Array>() {
                    for value in array.iter().take(MAX_ITEMS) {
                        if let (Some(id), Some(name)) = (text(&value, "id"), text(&value, "name")) {
                            list.push((id, name));
                        }
                    }
                }
                host_extras::set_elements(list);
            }
            Some("saved") => {
                if let Some(key) = field(&detail, "key").as_f64().filter(|k| k.is_finite() && *k >= 0.0) {
                    let ok = field(&detail, "ok").as_bool().unwrap_or(false);
                    let error = text(&detail, "error").unwrap_or_else(|| "the page could not store it".to_owned());
                    host_extras::answer_save(key as u64, if ok { Ok(()) } else { Err(error) });
                }
            }
            Some("opening") => {
                let fraction = field(&detail, "fraction").as_f64().filter(|f| f.is_finite()).map(|f| f.clamp(0.0, 1.0) as f32);
                host_extras::set_opening(text(&detail, "id"), fraction);
            }
            Some("ask") => {
                if let (Some(id), Some(method)) = (number(&detail, "id"), text(&detail, "method")) {
                    let params = text(&detail, "params").and_then(|p| serde_json::from_str(&p).ok()).unwrap_or_else(|| serde_json::json!({}));
                    let (request, reply) = ControlRequest::new(method, params);
                    // One at a time: the page waits for each answer, so these bytes are this request's.
                    host_control::hand_over(bytes(&detail, "bytes"));
                    if ASKS.with(|a| a.borrow().as_ref().is_some_and(|tx| tx.send(request).is_ok())) {
                        WAITING.with(|w| w.borrow_mut().push((id, reply)));
                    }
                }
            }
            Some("leave") => host_extras::ask_leave(text(&detail, "to").as_deref() != Some("computer")),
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
    post_values(kind, &extra.iter().map(|(k, v)| (*k, JsValue::from_str(v))).collect::<Vec<_>>());
}

/// [`post`] with any values (numbers, flags, bytes).
fn post_values(kind: &str, extra: &[(&str, JsValue)]) {
    let Some(window) = web_sys::window() else { return };
    let detail = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&detail, &JsValue::from_str("kind"), &JsValue::from_str(kind));
    for (k, v) in extra {
        let _ = js_sys::Reflect::set(&detail, &JsValue::from_str(k), v);
    }
    let init = web_sys::CustomEventInit::new();
    init.set_detail(&detail);
    if let Ok(event) = web_sys::CustomEvent::new_with_event_init_dict(FROM_APP, &init) {
        let _ = window.dispatch_event(&event);
    }
}

thread_local! {
    static ANNOUNCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The app's control queue, which has no port in a browser, and the page's requests waiting for an answer.
    static ASKS: RefCell<Option<Sender<ControlRequest>>> = const { RefCell::new(None) };
    static WAITING: RefCell<Vec<(usize, Receiver<serde_json::Value>)>> = const { RefCell::new(Vec::new()) };
}

/// The queue for `PhotocraftApp::with_control`.
pub fn asks() -> Receiver<ControlRequest> {
    let (tx, rx) = channel();
    ASKS.with(|a| *a.borrow_mut() = Some(tx));
    rx
}

/// Once per frame: says once that the app is running (the page then sends its messages), and passes on the app's
/// requests made since the last frame.
pub fn frame(ctx: &egui::Context) {
    WAITING.with(|w| {
        w.borrow_mut().retain(|(id, reply)| match reply.try_recv() {
            Ok(value) => {
                post_values("answer", &[("id", JsValue::from_f64(*id as f64)), ("reply", JsValue::from_str(&value.to_string()))]);
                false
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50)); // nothing else may draw while a job runs
                true
            }
            Err(TryRecvError::Disconnected) => false,
        });
    });
    if !ANNOUNCED.with(|a| a.replace(true)) {
        post("ready", &[]);
    }
    for request in host_extras::take_requests() {
        match request {
            HostRequest::Browse(shelf) => post("browse", &[("shelf", shelf.key())]),
            HostRequest::Open(id) => post("open", &[("id", &id)]),
            HostRequest::Refresh => post("refresh", &[]),
            HostRequest::Fullscreen => post("fullscreen", &[]),
            HostRequest::Save { key, name, mime, bytes, element, new_element, source } => {
                let optional = |v: Option<String>| v.map_or(JsValue::NULL, |s| JsValue::from_str(&s));
                post_values(
                    "save",
                    &[
                        ("key", JsValue::from_f64(key as f64)),
                        ("name", JsValue::from_str(&name)),
                        ("mime", JsValue::from_str(&mime)),
                        ("bytes", js_sys::Uint8Array::from(bytes.as_slice()).into()),
                        ("element", optional(element)),
                        ("newElement", optional(new_element.as_ref().map(|(n, _)| n.clone()))),
                        ("elementKind", optional(new_element.map(|(_, k)| k))),
                        ("source", optional(source)),
                    ],
                );
            }
            HostRequest::Unsaved(on) => post_values("unsaved", &[("on", JsValue::from_bool(on))]),
            HostRequest::Left(ok) => post_values("left", &[("ok", JsValue::from_bool(ok))]),
        }
    }
}
