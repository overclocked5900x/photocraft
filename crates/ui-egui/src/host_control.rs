//! GenUju: what its AI asks for that the control protocol doesn't have. Three methods beside the others
//! (`control.rs`), the same in both builds; the desktop build gets them over its control port, the web build from the
//! page that frames it (`apps/photocraft-web/src/host.rs`).
//!
//! - `genuju.picture {maxSide?}`: the open document, flattened, without the window around it → `{base64, mime, width, height}`
//! - `genuju.open {name, path?, asset?}`: a file as a document of its own → `{name, warnings}`
//! - `genuju.place {name, path?}`: a file as a layer of the open document, as `file.placeEmbedded` answers
//!
//! `path` is the desktop build's: GenUju's app brought that file there. The page hands its bytes over just before
//! ([`hand_over`]).

use std::cell::RefCell;

use base64::Engine as _;
use serde_json::{Value, json};

use crate::PhotocraftApp;
use crate::control::{ControlRequest, Outcome, run_waiting, wrap};

/// The largest side of a picture for an AI.
const MAX_SIDE: u64 = 2048;

thread_local! {
    static HANDED: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

/// The bytes of the file the next `genuju.open` or `genuju.place` is about.
pub fn hand_over(bytes: Option<Vec<u8>>) {
    HANDED.with(|h| *h.borrow_mut() = bytes);
}

pub(crate) fn methods(app: &mut PhotocraftApp, _ctx: &egui::Context, req: &ControlRequest) -> Option<Outcome> {
    let p = &req.params;
    Some(match req.method.as_str() {
        "genuju.picture" => wrap(picture(app, p)),
        "genuju.open" => wrap(open(app, p)),
        "genuju.place" => run_waiting(app, true, |app| place(app, p)),
        _ => return None,
    })
}

fn picture(app: &PhotocraftApp, p: &Value) -> Result<Value, String> {
    let doc = &app.session.active().ok_or("no document open")?.doc;
    let side = p.get("maxSide").and_then(Value::as_u64).unwrap_or(1024).clamp(1, MAX_SIDE) as u32;
    let image = photocraft_compose::thumbnail(doc, side);
    let encode = app.services.encode_png.as_ref().ok_or("no PNG encoder configured")?;
    let png = encode(image.width, image.height, &image.pixels)?;
    Ok(json!({
        "base64": base64::engine::general_purpose::STANDARD.encode(png),
        "mime": "image/png",
        "width": image.width,
        "height": image.height,
    }))
}

fn file(p: &Value) -> Result<(String, Vec<u8>), String> {
    let name = p.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or("missing `name`")?.to_owned();
    if let Some(bytes) = HANDED.with(|h| h.borrow_mut().take()) {
        return Ok((name, bytes));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = p.get("path").and_then(Value::as_str) {
        return std::fs::read(path).map(|bytes| (name, bytes)).map_err(|e| format!("the file couldn't be read: {e}"));
    }
    Err("no file came with it".to_owned())
}

fn open(app: &mut PhotocraftApp, p: &Value) -> Result<Value, String> {
    let (name, bytes) = file(p)?;
    // So Save to GenUju knows which asset it is.
    crate::host_extras::expect_source(&name, p.get("asset").and_then(Value::as_str).map(str::to_owned), None);
    let warnings = app.open_automation_bytes_with_approval(&name, &bytes, false)?;
    Ok(json!({"name": name, "warnings": warnings}))
}

fn place(app: &mut PhotocraftApp, p: &Value) -> Result<Value, String> {
    if app.session.active().is_none() {
        return Err("no document open".to_owned());
    }
    let (name, bytes) = file(p)?;
    app.place_bytes(&name, bytes, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::handle;

    fn call(app: &mut PhotocraftApp, method: &str, params: Value) -> Value {
        let (req, reply) = ControlRequest::new(method, params);
        match handle(app, &egui::Context::default(), &req) {
            Outcome::Done(v) => v,
            _ => reply.try_recv().unwrap_or_else(|_| json!({"pending": true})),
        }
    }

    #[test]
    fn a_file_opens_goes_in_as_a_layer_and_is_seen() {
        let services = crate::Services {
            encode_png: Some(Box::new(|w, h, rgba| {
                let image = photocraft_codecs::Image::from_u8(w, h, photocraft_codecs::ChannelLayout::Rgba, rgba.to_vec()).map_err(|e| e.to_string())?;
                photocraft_codecs::encode(&image, photocraft_codecs::Format::Png, &Default::default()).map_err(|e| e.to_string())
            })),
            import: Some(Box::new(|name, bytes, opts| photocraft_io::import_with_options(name, bytes, opts).map(|r| (r.document, r.warnings)).map_err(|e| e.to_string()))),
            ..Default::default()
        };
        let mut app = PhotocraftApp::new(photocraft_engine::Session::default(), services);
        assert_eq!(call(&mut app, "genuju.picture", json!({}))["ok"], false);
        assert_eq!(call(&mut app, "genuju.place", json!({"name": "a.png"}))["ok"], false);

        let encode = app.services.encode_png.take().unwrap();
        let png = encode(4, 2, &[200, 10, 10, 255].repeat(8)).unwrap();
        app.services.encode_png = Some(encode);
        hand_over(Some(png.clone()));
        let opened = call(&mut app, "genuju.open", json!({"name": "a.png", "asset": "x1"}));
        assert_eq!(opened["ok"], true, "{opened}");
        // The bytes are for one file only.
        assert_eq!(call(&mut app, "genuju.open", json!({"name": "a.png"}))["ok"], false);

        let layers = |app: &PhotocraftApp| photocraft_engine::inspect::document(app.session.active().unwrap())["layers"].as_array().unwrap().len();
        let before = layers(&app);
        hand_over(Some(png));
        let placed = call(&mut app, "genuju.place", json!({"name": "b.png"}));
        assert_eq!(placed["ok"], true, "{placed}");
        assert_eq!(layers(&app), before + 1);

        let seen = call(&mut app, "genuju.picture", json!({"maxSide": 2}));
        assert_eq!((seen["result"]["width"].as_u64(), seen["result"]["height"].as_u64()), (Some(2), Some(1)), "{seen}");
    }
}
