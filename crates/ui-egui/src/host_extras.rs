//! GenUju: what a hosting page adds to the app. A page that frames the web build (GenUju) names itself, sends
//! thumbnails of the user's pictures and opens them as documents; the app asks it to show its own picture window, to
//! open an item or to toggle full screen. With no hosting page none of this shows and the app is unchanged.
//!
//! The page's messages arrive through the web shell (`apps/photocraft-web/src/host.rs`); this module holds what they
//! said and draws the controls: the Assets button and full-screen icon in the title bar, the Assets panel
//! (Window › Assets), File › Open from Assets / Elements and the pictures on the Home screen.

use std::cell::RefCell;
use std::collections::HashMap;

use egui::{Rect, Sense, vec2};
use serde_json::{Value, json};

use crate::PhotocraftApp;
use crate::theme::Tokens;

/// Which of the page's two collections a picture belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Shelf {
    #[default]
    Assets,
    Elements,
}

impl Shelf {
    pub fn key(self) -> &'static str {
        match self {
            Shelf::Assets => "assets",
            Shelf::Elements => "elements",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "assets" => Some(Shelf::Assets),
            "elements" => Some(Shelf::Elements),
            _ => None,
        }
    }
}

/// One of the page's pictures: its id on the page, title, collection and an RGBA thumbnail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostItem {
    pub id: String,
    pub title: String,
    pub shelf: Shelf,
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

/// What the app asks of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostRequest {
    /// Show the page's picture window on this collection.
    Browse(Shelf),
    /// Open this item as a document.
    Open(String),
    /// Enter or leave full screen.
    Fullscreen,
}

#[derive(Default)]
struct State {
    host: Option<String>,
    fullscreen: bool,
    items: Vec<HostItem>,
    textures: HashMap<String, egui::TextureHandle>,
    requests: Vec<HostRequest>,
    panel_open: bool,
    shelf: Shelf,
    query: String,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

const PANEL_ID: &str = "window.panel.genujuAssets";

/// The page hosts the app and is called `name`.
pub fn set_host(name: String) {
    STATE.with(|s| s.borrow_mut().host = Some(name));
}

/// The host's name, when a page hosts the app.
pub fn host() -> Option<String> {
    STATE.with(|s| s.borrow().host.clone())
}

/// Whether a page hosts the app.
pub fn hosted() -> bool {
    STATE.with(|s| s.borrow().host.is_some())
}

/// The page entered or left full screen.
pub fn set_fullscreen(on: bool) {
    STATE.with(|s| s.borrow_mut().fullscreen = on);
}

/// The page's pictures, replacing what it sent before. Their textures are made when first drawn.
pub fn set_items(items: Vec<HostItem>) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.textures.clear();
        s.items = items;
    });
}

/// The requests made since the last call, for the web shell to pass on.
pub fn take_requests() -> Vec<HostRequest> {
    STATE.with(|s| std::mem::take(&mut s.borrow_mut().requests))
}

fn request(r: HostRequest) {
    STATE.with(|s| s.borrow_mut().requests.push(r));
}

/// Whether one of the host's commands can run: `None` for every other command.
pub fn enabled(id: &str) -> Option<bool> {
    matches!(id, "host.openAssets" | "host.openElements" | "host.fullscreen" | PANEL_ID).then(hosted)
}

/// The Window menu's check mark for the Assets panel.
pub fn checked(id: &str) -> Option<bool> {
    (id == PANEL_ID).then(|| STATE.with(|s| s.borrow().panel_open))
}

/// Runs one of the host's commands: `None` for every other command.
pub fn menu(id: &str, params: &Value) -> Option<Result<Value, String>> {
    if enabled(id).is_none() {
        return None;
    }
    if !hosted() {
        return Some(Err("PhotoCraft isn't running inside a page that has pictures to open".into()));
    }
    Some(Ok(match id {
        "host.openAssets" => {
            request(HostRequest::Browse(Shelf::Assets));
            json!({"browse": "assets"})
        }
        "host.openElements" => {
            request(HostRequest::Browse(Shelf::Elements));
            json!({"browse": "elements"})
        }
        "host.fullscreen" => {
            request(HostRequest::Fullscreen);
            json!({"fullscreen": true})
        }
        _ => {
            let open = STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.panel_open = params.get("show").and_then(Value::as_bool).unwrap_or(!s.panel_open);
                s.panel_open
            });
            json!({"visible": open})
        }
    }))
}

// ------------------------------------------------------------------------------------------------ title bar

/// The width the title bar keeps for [`assets_button`].
pub const ASSETS_BUTTON_WIDTH: f32 = 76.0;

/// The title bar's full-screen icon, drawn as the bar draws its search and appearance icons. Nothing without a host.
pub fn fullscreen_button(ui: &mut egui::Ui) {
    if !hosted() {
        return;
    }
    let on = STATE.with(|s| s.borrow().fullscreen);
    let tip = if on { tl!("Exit full screen") } else { tl!("Full screen") };
    if crate::icons::button(ui, "maximize-2", 28.0, on, tip).clicked() {
        request(HostRequest::Fullscreen);
    }
}

/// The title bar's Assets button: the bar's own flat icon-button look, with the word beside the icon.
pub fn assets_button(ui: &mut egui::Ui) {
    if !hosted() {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let label = tl!("Assets");
    let (rect, resp) = ui.allocate_exact_size(vec2(ASSETS_BUTTON_WIDTH, 28.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let resp = resp.on_hover_text(tl!("Your Assets and Elements"));
    let tint = crate::icons::button_chrome(ui, rect, false, resp.hovered());
    let icon = Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), vec2(15.0, 15.0));
    crate::icons::paint(ui, icon, "image", 15.0, tint);
    ui.painter().text(egui::pos2(rect.left() + 29.0, rect.center().y), egui::Align2::LEFT_CENTER, label, crate::theme::medium(12.5), t.text);
    if resp.clicked() {
        request(HostRequest::Browse(Shelf::Assets));
    }
}

// ------------------------------------------------------------------------------------------------ Assets panel

/// Window › Assets: a floating panel in the look of the app's other floating panels.
pub fn windows(ctx: &egui::Context) {
    if !hosted() || !STATE.with(|s| s.borrow().panel_open) {
        return;
    }
    let t = Tokens::get(ctx);
    let frame = egui::Frame::NONE
        .fill(t.card)
        .stroke(egui::Stroke::new(1.0, t.card_border))
        .corner_radius(egui::CornerRadius::same(t.radius_lg as u8))
        .shadow(egui::Shadow { offset: [0, 10], blur: 30, spread: 0, color: t.shadow })
        .inner_margin(egui::Margin::same(8));
    let mut close = false;
    egui::Window::new(tl!("Assets"))
        .id(egui::Id::new("genuju-assets-panel"))
        .title_bar(false)
        .resizable(false)
        .frame(frame)
        .default_pos(egui::pos2(360.0, 120.0))
        .show(ctx, |ui| {
            let width = 340.0;
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(tl!("Assets")).color(t.text).size(12.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::icons::button(ui, "x", 20.0, false, tl!("Close")).clicked() {
                        close = true;
                    }
                });
            });
            crate::widgets::hairline(ui);
            ui.add_space(4.0);
            shelf(ui, width, 76.0, 380.0);
        });
    if close {
        STATE.with(|s| s.borrow_mut().panel_open = false);
    }
}

// ------------------------------------------------------------------------------------------------ Home

/// The Home screen's pictures, above the drop area: a heading, the button for the page's full window and two rows
/// of pictures that scroll. Returns the height drawn (0 without a host).
pub fn home_shelf(ui: &mut egui::Ui, width: f32) -> f32 {
    if !hosted() {
        return 0.0;
    }
    let top = ui.cursor().top();
    let t = Tokens::get(ui.ctx());
    let name = host().unwrap_or_default();
    let width = width.min(ui.available_width());
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.horizontal(|ui| {
            let heading = crate::i18n::fmt(tl!("Your {host} Assets and Elements"), &[("host", &name)]);
            ui.label(egui::RichText::new(heading).font(crate::theme::semibold(13.0)).color(t.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if outline_button(ui, tl!("Open the full window")).clicked() {
                    let current = STATE.with(|s| s.borrow().shelf);
                    request(HostRequest::Browse(current));
                }
            });
        });
        ui.add_space(8.0);
        shelf(ui, width, 96.0, 2.0 * 96.0 + 6.0);
    });
    ui.cursor().top() - top
}

/// The Home screen's secondary button look (its Open… button): a hairline frame, a hover fill.
fn outline_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), crate::theme::semibold(12.5), t.text);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 24.0, 28.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, t.hover);
    }
    ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, t.text);
    resp
}

// ------------------------------------------------------------------------------------------------ the grid

/// A text tab: the current one in full text with an accent underline, the other dimmed.
fn tab(ui: &mut egui::Ui, label: &str, on: bool) -> bool {
    let t = Tokens::get(ui.ctx());
    let colour = if on { t.text } else { t.text_dim };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), crate::theme::semibold(12.5), colour);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 26.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, label));
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() && !on {
        ui.painter().rect_filled(rect, 4.0, t.hover);
    }
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, colour);
    if on {
        let line = Rect::from_min_max(egui::pos2(rect.left() + 6.0, rect.bottom() - 2.0), egui::pos2(rect.right() - 6.0, rect.bottom()));
        ui.painter().rect_filled(line, 1.0, t.accent);
    }
    resp.clicked()
}

/// The Assets / Elements tabs, the search field and the grid of `side`-point square pictures, at most `max_height`
/// tall (the rest scrolls). A click asks the page to open the picture.
fn shelf(ui: &mut egui::Ui, width: f32, side: f32, max_height: f32) {
    let (mut current, mut query) = STATE.with(|s| {
        let s = s.borrow();
        (s.shelf, s.query.clone())
    });
    ui.horizontal(|ui| {
        if tab(ui, tl!("Assets"), current == Shelf::Assets) {
            current = Shelf::Assets;
        }
        if tab(ui, tl!("Elements"), current == Shelf::Elements) {
            current = Shelf::Elements;
        }
        ui.add_space(8.0);
        ui.add(egui::TextEdit::singleline(&mut query).hint_text(tl!("Search")).desired_width(f32::INFINITY));
    });
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.shelf = current;
        s.query = query.clone();
    });
    ui.add_space(6.0);

    let needle = query.trim().to_lowercase();
    let shown: Vec<(String, String)> = STATE.with(|s| {
        s.borrow()
            .items
            .iter()
            .filter(|i| i.shelf == current && (needle.is_empty() || i.title.to_lowercase().contains(&needle)))
            .map(|i| (i.id.clone(), i.title.clone()))
            .collect()
    });
    let t = Tokens::get(ui.ctx());
    if shown.is_empty() {
        let text = if needle.is_empty() { tl!("Nothing here yet.") } else { tl!("Nothing matches.") };
        ui.label(egui::RichText::new(text).color(t.text_faint));
        return;
    }
    egui::ScrollArea::vertical().id_salt(("genuju-shelf", side as i32)).max_height(max_height).auto_shrink([false, true]).show(ui, |ui| {
        ui.set_width(width);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (id, title) in shown {
                let Some(texture) = texture(ui.ctx(), &id) else { continue };
                // Square tiles, cropped to fill, so the rows line up whatever the pictures' shapes.
                let size = texture.size_vec2().max(vec2(1.0, 1.0));
                let (u, v) = if size.x > size.y { (size.y / size.x, 1.0) } else { (1.0, size.x / size.y) };
                let uv = Rect::from_center_size(egui::pos2(0.5, 0.5), vec2(u, v));
                let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click());
                egui::Image::from_texture(egui::load::SizedTexture::new(texture.id(), vec2(side, side)))
                    .uv(uv)
                    .corner_radius(4.0)
                    .paint_at(ui, rect);
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.hovered() {
                    ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
                }
                if resp.on_hover_text(&title).clicked() {
                    request(HostRequest::Open(id));
                }
            }
        });
    });
}

/// The item's texture, made from its thumbnail the first time it is drawn.
fn texture(ctx: &egui::Context, id: &str) -> Option<egui::TextureHandle> {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(t) = s.textures.get(id) {
            return Some(t.clone());
        }
        let item = s.items.iter().find(|i| i.id == id)?;
        let image = egui::ColorImage::from_rgba_unmultiplied(item.size, &item.rgba);
        let handle = ctx.load_texture(format!("genuju-{id}"), image, egui::TextureOptions::LINEAR);
        s.textures.insert(id.to_owned(), handle.clone());
        Some(handle)
    })
}
