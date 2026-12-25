//! GenUju: the desktop program's line to the GenUju app on the same computer. The web build talks to the page that
//! frames it (`apps/photocraft-web/src/host.rs`); this does the same over a local connection, so the Assets button,
//! the pictures on Home and Save to GenUju work here too. Only builds with the `genuju` feature have it.
//!
//! GenUju writes where it listens (this computer only) and a key made anew at each start to [`bridge_file`]. While it
//! runs this stays connected, and tries again every [`RETRY`] when it doesn't: whichever starts first is fine. Without
//! GenUju none of its commands show.
//!
//! A message is two little-endian lengths, then that much JSON and that much data:
//!   `u32 json, u32 data, { kind, … }, bytes`
//! The kinds and their fields are the web host's, with its byte fields in the data: the file of `open` and `save`, and
//! for `items` every thumbnail's RGBA one after the other. Two are only here: `hello { key, app }`, the first one sent,
//! and `expect { name, asset }`, before GenUju starts the program with a file: which asset that file is.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use photocraft_ui_egui::PhotocraftApp;
use photocraft_ui_egui::host_extras::{self, HostItem, HostRequest, Shelf};
use serde_json::{Value, json};

const RETRY: Duration = Duration::from_secs(2);
/// The most a message may hold, the most pictures and the largest side of one: a mistake there can't fill the memory.
const MAX_JSON: usize = 8 << 20;
const MAX_DATA: usize = 1 << 30;
const MAX_ITEMS: usize = 2000;
const MAX_SIDE: usize = 512;

/// A message, or `None` when the connection ended.
type Incoming = Option<(Value, Vec<u8>)>;
type Outgoing = (Value, Vec<u8>);

/// Where GenUju says it listens: `{ "port": 1234, "key": "…" }`.
fn bridge_file() -> Option<PathBuf> {
    if let Some(file) = std::env::var_os("GENUJU_EDITORS").filter(|f| !f.is_empty()) {
        return Some(file.into());
    }
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?
    };
    Some(base.join("GenUju").join("editors.json"))
}

fn read(stream: &mut impl Read) -> io::Result<(Value, Vec<u8>)> {
    let mut lengths = [0u8; 8];
    stream.read_exact(&mut lengths)?;
    let [a, b, c, d, e, f, g, h] = lengths;
    let (json, data) = (u32::from_le_bytes([a, b, c, d]) as usize, u32::from_le_bytes([e, f, g, h]) as usize);
    if json > MAX_JSON || data > MAX_DATA {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message too large"));
    }
    let mut head = vec![0; json];
    stream.read_exact(&mut head)?;
    // Grown as it arrives, not on the length's word.
    let mut body = Vec::new();
    if stream.take(data as u64).read_to_end(&mut body)? != data {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok((serde_json::from_slice(&head)?, body))
}

fn write(stream: &mut impl Write, message: &Value, data: &[u8]) -> io::Result<()> {
    let head = serde_json::to_vec(message)?;
    let length = |n: usize| u32::try_from(n).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "message too large"));
    stream.write_all(&length(head.len())?.to_le_bytes())?;
    stream.write_all(&length(data.len())?.to_le_bytes())?;
    stream.write_all(&head)?;
    stream.write_all(data)?;
    stream.flush()
}

fn connect() -> Option<TcpStream> {
    let said: Value = serde_json::from_slice(&std::fs::read(bridge_file()?).ok()?).ok()?;
    let port = u16::try_from(said.get("port")?.as_u64()?).ok()?;
    let mut stream = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), RETRY).ok()?;
    let _ = stream.set_nodelay(true);
    write(&mut stream, &json!({"kind": "hello", "key": said.get("key")?, "app": "photocraft"}), &[]).ok()?;
    Some(stream)
}

/// Stays connected, on its own thread. `out` holds the way to the connection of the moment.
fn keep_connected(ctx: &egui::Context, incoming: &Sender<Incoming>, out: &Mutex<Option<Sender<Outgoing>>>) {
    loop {
        if let Some(mut stream) = connect()
            && let Ok(mut writing) = stream.try_clone()
        {
            let (tx, rx) = channel::<Outgoing>();
            let writer = std::thread::spawn(move || {
                for (message, data) in rx {
                    if write(&mut writing, &message, &data).is_err() {
                        break;
                    }
                }
                let _ = writing.shutdown(std::net::Shutdown::Both);
            });
            *out.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
            while let Ok(message) = read(&mut stream) {
                if incoming.send(Some(message)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
            // Its sender going ends the writer.
            *out.lock().unwrap_or_else(PoisonError::into_inner) = None;
            let _ = writer.join();
            if incoming.send(None).is_err() {
                return;
            }
            ctx.request_repaint();
        }
        std::thread::sleep(RETRY);
    }
}

/// Connects the program to GenUju, now and whenever GenUju starts.
pub fn start(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let files = app.services.inbox.get_or_insert_with(Default::default).clone();
    let out: Arc<Mutex<Option<Sender<Outgoing>>>> = Arc::default();
    let (tx, rx) = channel();
    let (thread_ctx, thread_out) = (ctx.clone(), out.clone());
    let started = std::thread::Builder::new().name("genuju".into()).spawn(move || keep_connected(&thread_ctx, &tx, &thread_out));
    if let Err(e) = started {
        log::warn!("GenUju: {e}");
        return;
    }
    let mut saving = Vec::new();
    host_extras::set_pump(Box::new(move |ctx| {
        take(&rx, &mut saving, |name, data| files.lock().unwrap_or_else(PoisonError::into_inner).push((name, data)), ctx);
        host_extras::set_fullscreen(ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)));
        for request in host_extras::take_requests() {
            let message = match request {
                // The program's own panel has them, so nobody is sent to another window for a picture.
                HostRequest::Browse(shelf) => {
                    host_extras::show_panel(shelf);
                    continue;
                }
                HostRequest::Fullscreen => {
                    let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!on));
                    continue;
                }
                HostRequest::Open(id) => (json!({"kind": "open", "id": id}), Vec::new()),
                HostRequest::Refresh => (json!({"kind": "refresh"}), Vec::new()),
                HostRequest::Save { key, name, mime, bytes, element, new_element, source } => {
                    saving.push(key);
                    let (new_element, element_kind) = new_element.unzip();
                    let message = json!({
                        "kind": "save", "key": key, "name": name, "mime": mime, "element": element,
                        "newElement": new_element, "elementKind": element_kind, "source": source,
                    });
                    (message, bytes)
                }
                // Closing this program asks about unsaved work itself.
                HostRequest::Unsaved(_) | HostRequest::Left(_) => continue,
            };
            let sent = out.lock().unwrap_or_else(PoisonError::into_inner).as_ref().is_some_and(|out| out.send(message).is_ok());
            if !sent {
                fail(&mut saving);
            }
        }
    }));
}

/// Saves nobody will answer any more.
fn fail(saving: &mut Vec<u64>) {
    for key in saving.drain(..) {
        host_extras::answer_save(key, Err("GenUju was closed. Open it and save again".into()));
    }
}

/// Everything that has arrived since the last frame.
fn take(rx: &Receiver<Incoming>, saving: &mut Vec<u64>, mut open: impl FnMut(String, Vec<u8>), ctx: &egui::Context) {
    let mut any = false;
    for message in rx.try_iter() {
        any = true;
        let Some((message, data)) = message else {
            host_extras::clear_host();
            fail(saving);
            continue;
        };
        let text = |name: &str| message.get(name).and_then(Value::as_str).map(str::to_owned);
        match message.get("kind").and_then(Value::as_str) {
            Some("host") => host_extras::set_host(text("name").unwrap_or_else(|| "GenUju".to_owned())),
            // Signed out there: nothing to show or to save to.
            Some("noHost") => {
                host_extras::clear_host();
                fail(saving);
            }
            Some("items") => host_extras::set_items(items(&message, &data)),
            Some("elements") => {
                let list = message.get("elements").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
                let pair = |v: &Value| Some((v.get("id")?.as_str()?.to_owned(), v.get("name")?.as_str()?.to_owned()));
                host_extras::set_elements(list.iter().take(MAX_ITEMS).filter_map(pair).collect());
            }
            Some("open") => {
                if let Some(name) = text("name") {
                    host_extras::expect_source(&name, text("asset"), text("element"));
                    open(name, data);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
            Some("expect") => {
                if let Some(name) = text("name") {
                    host_extras::expect_source(&name, text("asset"), None);
                }
            }
            Some("saved") => {
                if let Some(key) = message.get("key").and_then(Value::as_u64) {
                    saving.retain(|k| *k != key);
                    let ok = message.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    host_extras::answer_save(key, if ok { Ok(()) } else { Err(text("error").unwrap_or_else(|| "GenUju could not store it".to_owned())) });
                }
            }
            Some("opening") => {
                let fraction = message.get("fraction").and_then(Value::as_f64).map(|f| f.clamp(0.0, 1.0) as f32);
                host_extras::set_opening(text("id"), fraction);
            }
            _ => {}
        }
    }
    if any {
        ctx.request_repaint();
    }
}

/// The pictures of an `items` message, up to the first one that doesn't fit the data that came with it.
fn items(message: &Value, data: &[u8]) -> Vec<HostItem> {
    let mut rest = data;
    let list = message.get("items").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .take(MAX_ITEMS)
        .map_while(|v| {
            let side = |name| v.get(name).and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).filter(|n| (1..=MAX_SIDE).contains(n));
            let (w, h) = (side("w")?, side("h")?);
            let (rgba, after) = rest.split_at_checked(w * h * 4)?;
            rest = after;
            Some(HostItem {
                id: v.get("id")?.as_str()?.to_owned(),
                title: v.get("title").and_then(Value::as_str).unwrap_or_default().to_owned(),
                shelf: v.get("shelf").and_then(Value::as_str).and_then(Shelf::from_key).unwrap_or_default(),
                size: [w, h],
                rgba: rgba.to_vec(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_comes_back_as_it_was_sent() {
        let mut wire = Vec::new();
        write(&mut wire, &json!({"kind": "open", "name": "Fähre.png"}), &[1, 2, 3]).unwrap();
        write(&mut wire, &json!({"kind": "refresh"}), &[]).unwrap();
        let mut from = wire.as_slice();
        assert_eq!(read(&mut from).unwrap(), (json!({"kind": "open", "name": "Fähre.png"}), vec![1, 2, 3]));
        assert_eq!(read(&mut from).unwrap().0["kind"], "refresh");
        assert!(read(&mut from).is_err());
    }

    #[test]
    fn lengths_past_the_limits_or_the_data_are_refused() {
        assert!(read(&mut [0xff; 8].as_slice()).is_err());
        let mut short = vec![2, 0, 0, 0, 0, 0, 0, 1];
        short.extend(b"{}only this");
        assert!(read(&mut short.as_slice()).is_err());
    }

    #[test]
    fn pictures_take_their_part_of_the_data_in_turn() {
        let message = json!({"items": [
            {"id": "a:1", "title": "One", "shelf": "assets", "w": 1, "h": 1},
            {"id": "e:2", "title": "@Two", "shelf": "elements", "w": 1, "h": 2},
            {"id": "a:3", "w": 9, "h": 9},
        ]});
        let found = items(&message, &[1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2]);
        assert_eq!(found.len(), 2, "the last one's picture isn't there");
        assert_eq!((found[0].rgba.as_slice(), found[0].shelf), ([1, 1, 1, 1].as_slice(), Shelf::Assets));
        assert_eq!((found[1].size, found[1].shelf), ([1, 2], Shelf::Elements));
        assert!(items(&json!({"items": [{"id": "x", "w": 100_000, "h": 100_000}]}), &[]).is_empty());
    }

    #[test]
    fn a_save_nobody_can_answer_fails_when_genuju_goes() {
        let (tx, rx) = channel();
        let (mut saving, mut opened) = (vec![7], Vec::new());
        let ctx = egui::Context::default();
        tx.send(Some((json!({"kind": "host", "name": "GenUju"}), Vec::new()))).unwrap();
        tx.send(Some((json!({"kind": "open", "name": "a.png", "asset": "x"}), vec![9]))).unwrap();
        take(&rx, &mut saving, |name, data| opened.push((name, data)), &ctx);
        assert!(host_extras::hosted());
        assert_eq!(opened, [("a.png".to_owned(), vec![9])]);
        assert_eq!(saving, [7]);
        tx.send(None).unwrap();
        take(&rx, &mut saving, |_, _| {}, &ctx);
        assert!(!host_extras::hosted() && saving.is_empty());
    }
}
