//! GenUju: what a hosting page adds to the app. A page that frames the web build (GenUju) names itself, sends
//! thumbnails of the user's pictures and opens them as documents; the app asks it to show its own picture window, to
//! open an item or to toggle full screen. With no hosting page none of this shows and the app is unchanged.
//!
//! The page's messages arrive through the web shell (`apps/photocraft-web/src/host.rs`); this module holds what they
//! said and draws the controls: the Assets button and full-screen icon in the title bar, the Assets panel
//! (Window › Assets), File › Open from Assets / Elements and the pictures on the Home screen.
//!
//! It also saves to the page: File › Save to GenUju asks where
//! and in which flat format, sends the picture to the page, and marks the document saved once the page says it is
//! stored. The unsaved-changes prompt offers it, and the page can ask for every unsaved document to be saved before
//! it is left.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use egui::{Rect, Sense, vec2};
use photocraft_doc::DocId;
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
    /// Read the pictures again and send them.
    Refresh,
    /// Enter or leave full screen.
    Fullscreen,
    /// Store this picture in the page's Assets (and in an Element when `element` is set); `source` is the asset it
    /// was edited from. The page answers with [`answer_save`] and the same `key`.
    /// `new_element` is (name, kind) for an Element the page makes first.
    Save { key: u64, name: String, mime: String, bytes: Vec<u8>, element: Option<String>, new_element: Option<(String, String)>, source: Option<String> },
    /// Whether any document has unsaved changes (sent when that changes).
    Unsaved(bool),
    /// The answer to the page's [`ask_leave`]: true once every unsaved document is saved (or there were none).
    Left(bool),
}

/// A picture being opened: its id, how far its download is (when the page knows), and when it was first drawn
/// (egui's clock), which turns the spinner and ends a mark the page never clears.
struct Opening {
    id: String,
    fraction: Option<f32>,
    at: Option<f64>,
}

/// The longest a picture shows it is opening when the page never says it is done.
const OPENING_MAX: f64 = 120.0;

#[derive(Default)]
struct State {
    host: Option<String>,
    fullscreen: bool,
    items: Vec<HostItem>,
    textures: HashMap<String, egui::TextureHandle>,
    /// When the refresh button was pressed (egui's clock), while its icon turns, and whether the page has answered.
    refreshing: Option<f64>,
    refreshed: bool,
    /// The picture being opened: clicked here or named by the page, until the page says it is done.
    opening: Option<Opening>,
    requests: Vec<HostRequest>,
    panel_open: bool,
    shelf: Shelf,
    query: String,
    /// The page's Elements, as (id, name), for the save box.
    elements: Vec<(String, String)>,
    /// Pictures the page opened whose documents haven't appeared yet.
    pending: Vec<Pending>,
    /// Every document seen so far, and where the ones the page opened came from.
    seen: HashSet<DocId>,
    sources: HashMap<DocId, Source>,
    save_box: Option<SaveBox>,
    next_key: u64,
    answers: Vec<(u64, Result<(), String>)>,
    unsaved_sent: Option<bool>,
    leave_ask: Option<bool>,
    leaving: bool,
    leave_done: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

const PANEL_ID: &str = "window.panel.genujuAssets";

/// The page hosts the app and is called `name`.
pub fn set_host(name: String) {
    STATE.with(|s| s.borrow_mut().host = Some(name));
}

/// The host is gone (the desktop program's connection to GenUju ended): its commands and pictures go too.
pub fn clear_host() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        (s.host, s.opening, s.panel_open, s.refreshed) = (None, None, false, true);
        s.items.clear();
        s.textures.clear();
        s.elements.clear();
    });
}

/// Opens the Assets panel on this collection, or closes it when it already shows it.
pub fn show_panel(shelf: Shelf) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        (s.panel_open, s.shelf) = (!(s.panel_open && s.shelf == shelf), shelf);
    });
}

type Pump = Box<dyn FnMut(&egui::Context)>;

thread_local! {
    static PUMP: RefCell<Option<Pump>> = const { RefCell::new(None) };
}

/// The desktop program's connection to GenUju (`apps/photocraft/src/genuju.rs`): run once a frame, it hands over what
/// has arrived and passes the requests on. The web shell does both itself.
pub fn set_pump(pump: Pump) {
    PUMP.with(|p| *p.borrow_mut() = Some(pump));
}

/// Whether this is GenUju's desktop build, which GenUju itself updates.
pub fn desktop_build() -> bool {
    PUMP.with(|p| p.borrow().is_some())
}

/// Runs the pump, before the frame opens the files that have arrived.
pub fn pump(ctx: &egui::Context) {
    PUMP.with(|p| {
        if let Some(pump) = p.borrow_mut().as_mut() {
            pump(ctx);
        }
    });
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

/// The page's pictures, replacing what it sent before. Their textures are made when first drawn; a picture that is
/// still there unchanged keeps its own, since the page sends the list again whenever one is added.
pub fn set_items(items: Vec<HostItem>) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let State { items: before, textures, .. } = &mut *s;
        let old: HashMap<&str, &HostItem> = before.iter().map(|i| (i.id.as_str(), i)).collect();
        let same: HashSet<&str> =
            items.iter().filter(|i| old.get(i.id.as_str()).is_some_and(|o| o.size == i.size && o.rgba == i.rgba)).map(|i| i.id.as_str()).collect();
        textures.retain(|id, _| same.contains(id.as_str()));
        s.items = items;
        s.refreshed = true;
    });
}

/// The page is opening the picture `id` (`fraction` of its download is here, when known), or, with `None`, is done.
pub fn set_opening(id: Option<String>, fraction: Option<f32>) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.opening = match (id, s.opening.take()) {
            (None, _) => None,
            (Some(id), Some(o)) if o.id == id => Some(Opening { fraction: fraction.or(o.fraction), ..o }),
            (Some(id), _) => Some(Opening { id, fraction, at: None }),
        };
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
    matches!(id, "host.openAssets" | "host.openElements" | "host.fullscreen" | "host.saveToGenuju" | LEAVE | PANEL_ID).then(hosted)
}

/// The Window menu's check mark for the Assets panel.
pub fn checked(id: &str) -> Option<bool> {
    (id == PANEL_ID).then(|| STATE.with(|s| s.borrow().panel_open))
}

/// Runs one of the host's commands: `None` for every other command.
pub fn menu(app: &mut PhotocraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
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
        "host.saveToGenuju" => return Some(open_for_active(app)),
        // Run by the unsaved-changes prompt once every document is answered (see `discard_ui::start_leave`).
        LEAVE => {
            STATE.with(|s| s.borrow_mut().leave_done = true);
            json!({"left": true})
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
                ui.label(egui::RichText::new(tl!("Image Assets")).color(t.text).size(12.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::icons::button(ui, "x", 20.0, false, tl!("Close")).clicked() {
                        close = true;
                    }
                    refresh_button(ui, 20.0);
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

/// The Home panels' outline before hover: halfway between the app's separator and its faint text, so it shows
/// without standing out.
pub fn quiet_line(t: &Tokens) -> egui::Color32 {
    let (a, b) = (t.separator, t.text_faint);
    let mid = |x: u8, y: u8| ((x as u16 + y as u16) / 2) as u8;
    egui::Color32::from_rgb(mid(a.r(), b.r()), mid(a.g(), b.g()), mid(a.b(), b.b()))
}

/// The Home screen's left panel, `size` points: a heading with the button for the page's full window, the Assets /
/// Elements tabs and search, and the pictures filling the rest (they scroll). A thin outline that brightens a little
/// while the pointer is over it, as the drop panel beside it does. Nothing without a host.
pub fn home_panel(ui: &mut egui::Ui, size: egui::Vec2) {
    if !hosted() {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let over = ui.rect_contains_pointer(rect);
    ui.painter().rect_stroke(rect, 8.0, egui::Stroke::new(1.0, if over { t.text_dim } else { quiet_line(&t) }), egui::StrokeKind::Inside);
    let inner = rect.shrink(16.0);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    ui.horizontal(|ui| {
        ui.set_width(inner.width());
        ui.label(egui::RichText::new(tl!("Image Assets")).font(crate::theme::semibold(13.0)).color(t.text));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // The desktop build has no page to open it on: this is the whole list there.
            if !desktop_build() && outline_button(ui, tl!("Open the full window")).clicked() {
                let current = STATE.with(|s| s.borrow().shelf);
                request(HostRequest::Browse(current));
            }
            refresh_button(ui, 28.0);
        });
    });
    ui.add_space(10.0);
    // The tabs row is 26 points and 6 below it; the pictures take what is left.
    let grid = (inner.bottom() - ui.cursor().top() - 32.0).max(60.0);
    shelf(&mut ui, inner.width(), 96.0, grid);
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

/// The shortest and longest the refresh icon turns, in seconds: long enough to be seen, and not for ever when the
/// page never answers.
const TURN_MIN: f64 = 0.6;
const TURN_MAX: f64 = 15.0;

/// Whether the refresh icon still turns `passed` seconds after the click.
fn turning(passed: f64, answered: bool) -> bool {
    passed < TURN_MIN || (!answered && passed < TURN_MAX)
}

/// Asks the page for the pictures again. The icon turns until they are here; the pictures on show stay meanwhile.
fn refresh_button(ui: &mut egui::Ui, side: f32) {
    let label = tl!("Refresh");
    let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let resp = resp.on_hover_text(label).on_hover_cursor(egui::CursorIcon::PointingHand);
    let tint = crate::icons::button_chrome(ui, rect, false, resp.hovered());
    let now = ui.input(|i| i.time);
    let passed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.refreshing.is_some_and(|at| !turning(now - at, s.refreshed)) {
            s.refreshing = None;
        }
        s.refreshing.map(|at| now - at)
    });
    let angle = passed.map_or(0.0, |p| (p * std::f64::consts::TAU / 0.9) as f32);
    let icon = Rect::from_center_size(rect.center(), vec2(side * 0.52, side * 0.52));
    crate::icons::image("rotate-cw", icon.width(), tint).rotate(angle, vec2(0.5, 0.5)).paint_at(ui, icon);
    if passed.is_some() {
        ui.ctx().request_repaint();
    } else if resp.clicked() {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.refreshing = Some(now);
            s.refreshed = false;
            s.requests.push(HostRequest::Refresh);
        });
        ui.ctx().request_repaint();
    }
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

/// The Assets / Elements tabs, the search field and the grid of square pictures about `target` points wide, sized so
/// whole columns fill `width`, at most `max_height` tall (the rest scrolls). A click asks the page to open the picture.
fn shelf(ui: &mut egui::Ui, width: f32, target: f32, max_height: f32) {
    let columns = ((width + 6.0) / (target + 6.0)).floor().max(1.0);
    let side = ((width - 6.0 * (columns - 1.0)) / columns).floor();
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
    egui::ScrollArea::vertical().id_salt(("genuju-shelf", target as i32)).max_height(max_height).auto_shrink([false, true]).show(ui, |ui| {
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
                egui::Image::from_texture(egui::load::SizedTexture::new(texture.id(), vec2(side, side))).uv(uv).corner_radius(4.0).paint_at(ui, rect);
                let busy = opening_mark(ui, rect, &id);
                let resp = if busy { resp } else { resp.on_hover_cursor(egui::CursorIcon::PointingHand) };
                if resp.hovered() && !busy {
                    ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
                }
                // A picture already opening takes no second click; another picture still may.
                if resp.on_hover_text(&title).clicked() && !busy {
                    set_opening(Some(id.clone()), None);
                    request(HostRequest::Open(id));
                }
            }
        });
    });
}

/// While the picture `id` is opening, darkens its tile and draws a spinner on it, or a ring that fills as its download
/// comes in, from the moment it is clicked. Returns whether it is opening.
fn opening_mark(ui: &mut egui::Ui, rect: Rect, id: &str) -> bool {
    let now = ui.input(|i| i.time);
    let (passed, fraction) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(o) = s.opening.as_mut().filter(|o| o.id == id) else { return (None, None) };
        let at = *o.at.get_or_insert(now);
        if now - at > OPENING_MAX {
            s.opening = None;
            return (None, None);
        }
        (Some(now - at), o.fraction)
    });
    let Some(passed) = passed else { return false };
    ui.ctx().request_repaint();
    let painter = ui.painter();
    painter.rect_filled(rect, 4.0, egui::Color32::from_black_alpha(140));
    let radius = (rect.width().min(rect.height()) * 0.16).clamp(8.0, 16.0);
    let stroke = egui::Stroke::new(3.0, egui::Color32::WHITE);
    let track = egui::Stroke::new(3.0, egui::Color32::from_white_alpha(70));
    painter.circle_stroke(rect.center(), radius, track);
    // A ring that fills from the top once the download's size is known; a turning arc before.
    let (start, sweep) = match fraction {
        Some(f) => (-std::f32::consts::FRAC_PI_2, f.clamp(0.02, 1.0) * std::f32::consts::TAU),
        None => ((passed * std::f64::consts::TAU / 0.8) as f32, std::f32::consts::TAU * 0.28),
    };
    let steps = ((sweep / std::f32::consts::TAU) * 48.0).ceil().max(2.0) as usize;
    let points: Vec<egui::Pos2> = (0..=steps)
        .map(|i| {
            let a = start + sweep * i as f32 / steps as f32;
            rect.center() + radius * vec2(a.cos(), a.sin())
        })
        .collect();
    painter.add(egui::Shape::line(points, stroke));
    true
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

// ------------------------------------------------------------------------------------------------ saving to the page

/// The command the unsaved-changes prompt runs once the page's "save before leaving" is done.
pub const LEAVE: &str = "host.leave";

/// The flat formats the page's Assets take. Layered files (PSD, layered TIFF) are saved to the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flat {
    Png,
    Jpeg,
    Webp,
    Gif,
}

impl Flat {
    const ALL: [Flat; 4] = [Flat::Png, Flat::Jpeg, Flat::Webp, Flat::Gif];

    fn ext(self) -> &'static str {
        match self {
            Flat::Png => "png",
            Flat::Jpeg => "jpg",
            Flat::Webp => "webp",
            Flat::Gif => "gif",
        }
    }

    fn mime(self) -> &'static str {
        match self {
            Flat::Png => "image/png",
            Flat::Jpeg => "image/jpeg",
            Flat::Webp => "image/webp",
            Flat::Gif => "image/gif",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Flat::Png => "PNG",
            Flat::Jpeg => "JPEG",
            Flat::Webp => "WebP",
            Flat::Gif => "GIF",
        }
    }

    /// The format a file name's extension names, when it is one of these.
    fn from_name(name: &str) -> Option<Self> {
        let (_, ext) = name.rsplit_once('.')?;
        match ext.to_ascii_lowercase().as_str() {
            "png" => Some(Flat::Png),
            "jpg" | "jpeg" => Some(Flat::Jpeg),
            "webp" => Some(Flat::Webp),
            "gif" => Some(Flat::Gif),
            _ => None,
        }
    }
}

/// A file name without its extension (only a short run of letters and digits after the last dot counts as one).
fn base(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && (2..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) => stem,
        _ => name,
    }
}

/// Where a document the page opened came from: the asset (the copy names it as what it was edited from), the Element
/// it was picked in, and its format.
#[derive(Clone, Debug, Default)]
struct Source {
    asset: Option<String>,
    element: Option<String>,
    original: Option<Flat>,
}

struct Pending {
    stem: String,
    source: Source,
}

/// File › Save to GenUju while it is up.
struct SaveBox {
    doc: DocId,
    /// Save into an Element (one of the page's, by name, or a new one) as well as Assets.
    to_element: bool,
    /// The Element's name as typed, without the @.
    element_text: String,
    /// A new Element's type, an index into [`KINDS`].
    new_kind: usize,
    /// `None` is "Same as original".
    choice: Option<Flat>,
    original: Option<Flat>,
    name: String,
    layered: bool,
    /// The save sent to the page and the document's revision then, while it is being stored.
    busy: Option<(u64, u64)>,
    error: Option<String>,
}

/// The page's Elements, as (id, name).
pub fn set_elements(list: Vec<(String, String)>) {
    STATE.with(|s| s.borrow_mut().elements = list);
}

/// The page is opening a file called `name`: the document it becomes came from `asset`, picked in `element`.
pub fn expect_source(name: &str, asset: Option<String>, element: Option<String>) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.pending.push(Pending { stem: base(name).to_owned(), source: Source { asset, element, original: Flat::from_name(name) } });
        // Opens that never turn into documents (a file that failed) mustn't pile up.
        let extra = s.pending.len().saturating_sub(20);
        s.pending.drain(..extra);
    });
}

/// The page's answer to a [`HostRequest::Save`].
pub fn answer_save(key: u64, result: Result<(), String>) {
    STATE.with(|s| s.borrow_mut().answers.push((key, result)));
}

/// The page is being left: save every unsaved document to the page (`to_host`) or to the computer, then answer with
/// [`HostRequest::Left`].
pub fn ask_leave(to_host: bool) {
    STATE.with(|s| s.borrow_mut().leave_ask = Some(to_host));
}

/// Whether the save box is up (the unsaved-changes prompt hides meanwhile).
pub fn save_box_open() -> bool {
    STATE.with(|s| s.borrow().save_box.is_some())
}

/// File › Save to GenUju for the active document.
pub fn open_for_active(app: &mut PhotocraftApp) -> Result<Value, String> {
    if !hosted() {
        return Err("PhotoCraft isn't running inside a page it can save to".into());
    }
    let doc = app.session.active().ok_or("no document")?.doc.id;
    open_save_box(app, doc, false);
    Ok(json!({"dialog": "saveToGenuju"}))
}

/// Puts up the save box for `doc`.
pub fn open_save_box(app: &mut PhotocraftApp, doc: DocId, _from_prompt: bool) {
    let Some(st) = app.session.documents().iter().find(|d| d.doc.id == doc) else { return };
    let (name, path, layered) = (st.doc.name.clone(), st.path.clone(), crate::services::plain_raster(&st.doc).is_none());
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let source = s.sources.get(&doc).cloned().unwrap_or_default();
        let original = source.original.or_else(|| path.as_deref().and_then(Flat::from_name)).or_else(|| Flat::from_name(&name));
        // Opened from an Element: saved into it again unless changed.
        let element_text = source.element.and_then(|e| s.elements.iter().find(|(id, _)| *id == e).map(|(_, n)| n.clone())).unwrap_or_default();
        let choice = if original.is_some() { None } else { Some(Flat::Png) };
        let to_element = !element_text.is_empty();
        s.save_box = Some(SaveBox {
            doc,
            to_element,
            element_text,
            new_kind: 0,
            choice,
            original,
            name: base(&name).trim().to_owned(),
            layered,
            busy: None,
            error: None,
        });
    });
}

/// A name the page can store: no path characters, at most 80 characters.
fn clean(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { ' ' } else { c }).collect();
    let cleaned: String = cleaned.trim().chars().take(80).collect();
    if cleaned.is_empty() { "picture".into() } else { cleaned }
}

/// The types a new Element can have, as the page names them and as the box shows them.
const KINDS: [(&str, &str); 4] = [("CHARACTER", "Character"), ("LOCATION", "Location"), ("PROP", "Prop"), ("STYLE", "Style")];

/// A typed Element name: no @, no spaces around it.
fn element_name(text: &str) -> &str {
    text.trim().trim_start_matches('@').trim()
}

/// The page's Element called `text` (letter case ignored), as (id, name).
fn find_element(elements: &[(String, String)], text: &str) -> Option<(String, String)> {
    let want = element_name(text);
    elements.iter().find(|(_, n)| !want.is_empty() && n.eq_ignore_ascii_case(want)).cloned()
}

/// Encodes the box's document in its format and sends it to the page.
fn start_save(app: &PhotocraftApp) -> Result<(), String> {
    let (doc, flat, name, to_element, element_text, new_kind) = STATE
        .with(|s| {
            s.borrow()
                .save_box
                .as_ref()
                .map(|b| (b.doc, b.choice.or(b.original).unwrap_or(Flat::Png), b.name.clone(), b.to_element, b.element_text.clone(), b.new_kind))
        })
        .ok_or("nothing to save")?;
    let (element, new_element) = if !to_element {
        (None, None)
    } else if let Some((id, _)) = STATE.with(|s| find_element(&s.borrow().elements, &element_text)) {
        (Some(id), None)
    } else if element_name(&element_text).is_empty() {
        return Err("type the Element's name after the @".into());
    } else {
        (None, Some((element_name(&element_text).to_owned(), KINDS[new_kind.min(KINDS.len() - 1)].0.to_owned())))
    };
    let st = app.session.documents().iter().find(|d| d.doc.id == doc).ok_or("that picture is closed")?;
    let export = app.services.export.as_ref().ok_or("this build can't write pictures")?;
    let file = format!("{}.{}", clean(&name), flat.ext());
    let mut settings = crate::ExportSettings::default();
    if flat == Flat::Jpeg {
        settings.jpeg_quality = Some(92);
    }
    let (bytes, _warnings) = export(&st.doc, &file, &settings)?;
    let revision = st.revision;
    let key = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.next_key += 1;
        let key = s.next_key;
        if let Some(b) = s.save_box.as_mut() {
            (b.busy, b.error) = (Some((key, revision)), None);
        }
        key
    });
    let source = STATE.with(|s| s.borrow().sources.get(&doc).and_then(|x| x.asset.clone()));
    request(HostRequest::Save { key, name: file, mime: flat.mime().to_owned(), bytes, element, new_element, source });
    Ok(())
}

/// The page stored (or failed to store) save `key`: the document is saved, the box closes and a waiting
/// unsaved-changes prompt moves on; a failure shows in the box, which stays.
fn finish_save(app: &mut PhotocraftApp, ctx: &egui::Context, key: u64, result: Result<(), String>) {
    let Some((doc, revision, element)) = STATE.with(|s| {
        s.borrow()
            .save_box
            .as_ref()
            .and_then(|b| b.busy.filter(|b| b.0 == key).map(|busy| (b.doc, busy.1, b.to_element.then(|| element_name(&b.element_text).to_owned()))))
    }) else {
        return;
    };
    if let Err(e) = result {
        STATE.with(|s| {
            if let Some(b) = s.borrow_mut().save_box.as_mut() {
                (b.busy, b.error) = (None, Some(e));
            }
        });
        return;
    }
    // Saved as it was when sent. The session edits only its active document, so this one is made active for it.
    if let Some(i) = app.session.documents().iter().position(|d| d.doc.id == doc) {
        let before = app.session.active_index();
        app.session.set_active(i);
        if let Some(st) = app.session.active_mut()
            && st.revision == revision
        {
            st.saved_revision = revision;
        }
        if let Some(b) = before.filter(|&b| b != i) {
            app.session.set_active(b);
        }
    }
    app.ui.status = match element {
        Some(n) => crate::i18n::fmt(tl!("Saved to @{element}"), &[("element", &n)]),
        None => tl!("Saved to Assets").into(),
    };
    app.ui.status_error = false;
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.save_box = None;
    });
    crate::discard_ui::saved_document(app, ctx, doc);
}

/// Once per frame: notes where newly opened documents came from, takes the page's answers, runs a "save before
/// leaving" the page asked for, tells the page whether anything is unsaved and draws the save box.
pub fn frame(app: &mut PhotocraftApp, ctx: &egui::Context) {
    if !hosted() {
        return;
    }
    let docs: Vec<(DocId, String)> = app.session.documents().iter().map(|d| (d.doc.id, d.doc.name.clone())).collect();
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        for (id, name) in &docs {
            if s.seen.insert(*id)
                && let Some(i) = s.pending.iter().position(|p| name.starts_with(&p.stem))
            {
                let p = s.pending.remove(i);
                s.sources.insert(*id, p.source);
            }
        }
    });
    let answers = STATE.with(|s| std::mem::take(&mut s.borrow_mut().answers));
    for (key, result) in answers {
        finish_save(app, ctx, key, result);
    }
    if let Some(to_host) = STATE.with(|s| s.borrow_mut().leave_ask.take()) {
        if !app.has_unsaved_work() {
            request(HostRequest::Left(true));
        } else if crate::discard_ui::start_leave(app, to_host) {
            STATE.with(|s| (s.borrow_mut().leaving, s.borrow_mut().leave_done) = (true, false));
        } else {
            request(HostRequest::Left(false));
        }
    }
    if STATE.with(|s| s.borrow().leaving) && app.discard.is_none() && !save_box_open() {
        let done = STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.leaving = false;
            std::mem::take(&mut s.leave_done)
        });
        request(HostRequest::Left(done));
    }
    let unsaved = app.has_unsaved_work();
    if STATE.with(|s| s.borrow_mut().unsaved_sent.replace(unsaved)) != Some(unsaved) {
        request(HostRequest::Unsaved(unsaved));
    }
    save_box(app, ctx);
}

#[derive(Clone, Copy)]
enum BoxAction {
    Save,
    Cancel,
}

/// A section heading in the save box.
fn section(ui: &mut egui::Ui, label: &str) {
    let t = Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(label).font(crate::theme::semibold(12.0)).color(t.text_dim));
    ui.add_space(2.0);
}

/// File › Save to GenUju: where (Assets, or an Element: one typed with @ and picked from the matches, or a new one with
/// its type), the format (the original's, PNG, JPEG, WebP or GIF) and the name. A layered picture says its layers are
/// merged; File › Save As keeps them. The box keeps one size whatever is picked.
fn save_box(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let Some((mut to_element, mut element_text, mut new_kind, mut choice, original, mut name, layered, busy, error)) = STATE.with(|s| {
        s.borrow()
            .save_box
            .as_ref()
            .map(|b| (b.to_element, b.element_text.clone(), b.new_kind, b.choice, b.original, b.name.clone(), b.layered, b.busy.is_some(), b.error.clone()))
    }) else {
        return;
    };
    let elements = STATE.with(|s| s.borrow().elements.clone());
    let t = Tokens::get(ctx);
    let host = host().unwrap_or_default();
    let mut action = None;
    let modal = egui::Modal::new(egui::Id::unique("genuju-save-box")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(egui::RichText::new(crate::i18n::fmt(tl!("Save to {host}"), &[("host", &host)])).font(crate::theme::semibold(15.0)));
        ui.add_space(4.0);
        crate::widgets::hairline(ui);
        ui.add_space(8.0);
        ui.add_enabled_ui(!busy, |ui| {
            section(ui, tl!("Save to"));
            ui.horizontal(|ui| {
                if ui.radio(!to_element, tl!("Assets")).clicked() {
                    to_element = false;
                }
                if ui.radio(to_element, tl!("An Element (it shows in Assets too)")).clicked() {
                    to_element = true;
                }
            });
            ui.add_space(4.0);
            let typed = element_name(&element_text).to_lowercase();
            let exact = find_element(&elements, &element_text);
            // Up to three of the person's Elements that start with what is typed, then ones that contain it.
            let matches: Vec<String> = if !to_element || typed.is_empty() || exact.is_some() {
                Vec::new()
            } else {
                let mut m: Vec<String> = elements.iter().map(|(_, n)| n).filter(|n| n.to_lowercase().starts_with(&typed)).cloned().collect();
                m.extend(elements.iter().map(|(_, n)| n).filter(|n| !n.to_lowercase().starts_with(&typed) && n.to_lowercase().contains(&typed)).cloned());
                m.truncate(3);
                m
            };
            let field = ui
                .add_enabled_ui(to_element, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("@").color(t.text_dim));
                        crate::widgets::text_field(ui, egui::Id::unique("genuju-save-element"), &mut element_text, tl!("Element name"), 400.0, false)
                    })
                    .inner
                })
                .inner;
            // One line under the field, the same height whatever it says: where the picture goes, or the new
            // Element's type. The matches drop down over the box rather than taking room in it.
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.set_min_height(22.0);
                let hint = |ui: &mut egui::Ui, text: String| {
                    ui.label(egui::RichText::new(text).color(t.text_faint).size(11.5));
                };
                if !to_element {
                } else if let Some((_, n)) = &exact {
                    hint(ui, crate::i18n::fmt(tl!("Adds it to @{element}."), &[("element", n)]));
                } else if typed.is_empty() {
                    hint(ui, tl!("Type an Element's name, or a new one.").to_owned());
                } else {
                    hint(ui, tl!("New Element, type:").to_owned());
                    for (i, (_, label)) in KINDS.iter().enumerate() {
                        if ui.radio(new_kind == i, tl!(label)).clicked() {
                            new_kind = i;
                        }
                    }
                }
            });
            if !matches.is_empty() && !busy {
                let area = egui::Area::new(egui::Id::unique("genuju-save-matches"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(field.rect.left_bottom() + egui::vec2(0.0, 2.0))
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            let width = field.rect.width() - 12.0;
                            ui.set_width(width);
                            // Names start at the left, as in a menu.
                            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                                for n in &matches {
                                    if ui.add(egui::Button::selectable(false, format!("@{n}")).min_size(egui::vec2(width, 22.0))).clicked() {
                                        element_text = n.clone();
                                    }
                                }
                            });
                        });
                    });
                ctx.move_to_top(area.response.layer_id);
            }
            ui.add_space(8.0);
            section(ui, tl!("Format"));
            ui.horizontal_wrapped(|ui| {
                if let Some(o) = original
                    && ui.radio(choice.is_none(), crate::i18n::fmt(tl!("Same as original ({format})"), &[("format", o.label())])).clicked()
                {
                    choice = None;
                }
                for f in Flat::ALL {
                    if ui.radio(choice == Some(f), f.label()).clicked() {
                        choice = Some(f);
                    }
                }
            });
            ui.add_space(10.0);
            section(ui, tl!("Picture name"));
            crate::widgets::text_field(ui, egui::Id::unique("genuju-save-name"), &mut name, tl!("Picture name"), 420.0, false);
            ui.add_space(10.0);
            if layered {
                ui.label(egui::RichText::new(tl!("Layers are merged into one picture. To keep layers, use File › Save As.")).color(t.text_dim).size(11.5));
                ui.add_space(4.0);
            }
        });
        ui.add_space(8.0);
        // One line kept for "Saving…" or what went wrong, so the box keeps its size throughout.
        let (line, colour) = match (&error, busy) {
            (_, true) => (tl!("Saving…").to_owned(), t.text_dim),
            (Some(e), false) => (crate::i18n::fmt(tl!("Couldn't save: {error}"), &[("error", e)]), t.danger),
            (None, false) => (" ".to_owned(), t.text_dim),
        };
        ui.label(egui::RichText::new(line).color(colour).size(11.5));
        ui.add_space(8.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let row = [
                crate::widgets::DialogButton::new(crate::widgets::ButtonRole::Default, tl!("Save"), 84.0).enabled(!busy && !name.trim().is_empty()),
                crate::widgets::DialogButton::new(crate::widgets::ButtonRole::Cancel, tl!("Cancel"), 84.0).enabled(!busy),
            ];
            match crate::widgets::dialog_buttons(ui, &row) {
                Some(crate::widgets::ButtonRole::Default) => action = Some(BoxAction::Save),
                Some(crate::widgets::ButtonRole::Cancel) => action = Some(BoxAction::Cancel),
                _ => {}
            }
        });
    });
    if modal.should_close() && !busy {
        action = Some(BoxAction::Cancel);
    }
    if action.is_none() && !busy && !name.trim().is_empty() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        action = Some(BoxAction::Save);
    }
    STATE.with(|s| {
        if let Some(b) = s.borrow_mut().save_box.as_mut() {
            (b.to_element, b.element_text, b.new_kind, b.choice, b.name) = (to_element, element_text, new_kind, choice, name);
        }
    });
    match action {
        Some(BoxAction::Save) => {
            if let Err(e) = start_save(app) {
                STATE.with(|s| {
                    if let Some(b) = s.borrow_mut().save_box.as_mut() {
                        b.error = Some(e);
                    }
                });
            }
        }
        Some(BoxAction::Cancel) => STATE.with(|s| s.borrow_mut().save_box = None),
        None => {}
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;

    fn item(id: &str, shade: u8) -> HostItem {
        HostItem { id: id.into(), title: id.into(), shelf: Shelf::Assets, size: [1, 1], rgba: vec![shade; 4] }
    }

    #[test]
    fn opening_follows_the_page_and_ends_when_it_says_done() {
        let current = || STATE.with(|s| s.borrow().opening.as_ref().map(|o| (o.id.clone(), o.fraction)));
        set_opening(Some("a".into()), None);
        assert_eq!(current(), Some(("a".into(), None)));
        set_opening(Some("a".into()), Some(0.5));
        assert_eq!(current(), Some(("a".into(), Some(0.5))));
        // A later message without a size keeps the last one known.
        set_opening(Some("a".into()), None);
        assert_eq!(current(), Some(("a".into(), Some(0.5))));
        set_opening(Some("b".into()), None);
        assert_eq!(current(), Some(("b".into(), None)));
        set_opening(None, None);
        assert_eq!(current(), None);
    }

    #[test]
    fn the_icon_turns_until_the_page_answers_but_is_always_seen() {
        assert!(turning(0.1, true));
        assert!(!turning(1.0, true));
        assert!(turning(1.0, false));
        assert!(!turning(16.0, false));
    }

    #[test]
    fn a_new_list_keeps_the_textures_of_pictures_that_did_not_change() {
        let ctx = egui::Context::default();
        set_items(vec![item("same", 1), item("edited", 1), item("gone", 1)]);
        for id in ["same", "edited", "gone"] {
            assert!(texture(&ctx, id).is_some());
        }
        let before = texture(&ctx, "same").map(|t| t.id());
        set_items(vec![item("new", 1), item("same", 1), item("edited", 2)]);
        let kept = STATE.with(|s| s.borrow().textures.keys().cloned().collect::<Vec<_>>());
        assert_eq!(kept, ["same"]);
        assert_eq!(texture(&ctx, "same").map(|t| t.id()), before);
        assert!(texture(&ctx, "new").is_some());
        assert!(texture(&ctx, "gone").is_none());
    }
}
