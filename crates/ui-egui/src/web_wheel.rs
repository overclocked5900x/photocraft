//! GenUju: the mouse wheel in a browser. Called from `canvas/wheel_nav.rs` and `app.rs` (one marked line each).
//!
//! A browser reports one mouse wheel click as 100 pixels (Chrome, Edge, Safari) or 3 lines (Firefox), while
//! egui's web default counts 8 points as a line, and the zoom counts one line as one ×1.1 notch. So in a browser
//! one click of Alt + wheel zoomed about ×3.3 instead of ×1.1. And a Ctrl + wheel the app didn't see the Ctrl key
//! for (the frame without the keyboard) reaches it as a trackpad pinch of about ×2.7 a click.
//!
//! In a browser this makes one click one notch, Ctrl + wheel zoom one notch a click like Alt + wheel (the browser's
//! own habit), and any single zoom event at most one notch, so a trackpad pinch stays smooth. Outside a browser
//! nothing changes.

use egui::{Context, Event, MouseWheelUnit};

/// The points a browser reports for one mouse wheel click.
pub const NOTCH_POINTS: f32 = 100.0;
/// The points one wheel line counts in a browser: Firefox's 3 lines a click make one click.
pub const LINE_POINTS: f32 = NOTCH_POINTS / 3.0;
/// One notch's zoom, as everywhere in the app.
const NOTCH: f32 = 1.1;

/// Whether this is the browser build.
pub const WEB: bool = cfg!(target_arch = "wasm32");

/// The points one zoom notch is: a browser click, or egui's line elsewhere.
pub fn zoom_notch(line_scroll_speed: f32, web: bool) -> f32 {
    if web { NOTCH_POINTS } else { line_scroll_speed }
}

/// At setup: in a browser, a wheel line is a third of a click.
pub fn configure(ctx: &Context) {
    if WEB {
        ctx.options_mut(|o| o.input_options.line_scroll_speed = LINE_POINTS);
    }
}

/// Once per frame in a browser, before egui reads the input: Ctrl + wheel (without Alt or Shift) becomes a zoom of
/// one notch a click, and no single zoom event goes past one notch.
pub fn browser_wheel(events: &mut [Event]) {
    for event in events.iter_mut() {
        match event {
            Event::MouseWheel { unit, delta, modifiers, .. } if modifiers.ctrl && !modifiers.alt && !modifiers.shift => {
                let clicks = match unit {
                    MouseWheelUnit::Point => delta.y / NOTCH_POINTS,
                    MouseWheelUnit::Line => delta.y / 3.0,
                    MouseWheelUnit::Page => delta.y,
                };
                let factor = NOTCH.powf(clicks);
                *event = Event::Zoom(one_notch(factor));
            }
            Event::Zoom(factor) => *factor = one_notch(*factor),
            _ => {}
        }
    }
}

/// `factor`, at most one notch either way (1 when it isn't a usable number).
fn one_notch(factor: f32) -> f32 {
    if factor.is_finite() && factor > 0.0 { factor.clamp(1.0 / NOTCH, NOTCH) } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, MouseWheelSource, TouchPhase, vec2};

    fn wheel(unit: MouseWheelUnit, dy: f32, modifiers: Modifiers) -> Event {
        Event::MouseWheel { unit, delta: vec2(0.0, dy), modifiers, phase: TouchPhase::Move, source: MouseWheelSource::Unknown }
    }

    #[test]
    fn a_browser_click_is_one_notch_and_elsewhere_nothing_changes() {
        assert_eq!(zoom_notch(8.0, true), NOTCH_POINTS);
        assert_eq!(zoom_notch(40.0, false), 40.0);
        assert!((3.0 * LINE_POINTS - NOTCH_POINTS).abs() < 1e-3, "Firefox's 3 lines are one click");
    }

    #[test]
    fn ctrl_wheel_zooms_one_notch_a_click() {
        let mut events = [wheel(MouseWheelUnit::Point, 100.0, Modifiers::CTRL), wheel(MouseWheelUnit::Line, -3.0, Modifiers::CTRL)];
        browser_wheel(&mut events);
        assert!(matches!(events[0], Event::Zoom(f) if (f - 1.1).abs() < 1e-4));
        assert!(matches!(events[1], Event::Zoom(f) if (f - 1.0 / 1.1).abs() < 1e-4));
    }

    #[test]
    fn a_big_zoom_event_is_one_notch_and_other_wheels_are_left_alone() {
        let mut events = [Event::Zoom(2.7), Event::Zoom(1.02), wheel(MouseWheelUnit::Point, 100.0, Modifiers::ALT), wheel(MouseWheelUnit::Point, 100.0, Modifiers::CTRL | Modifiers::ALT)];
        browser_wheel(&mut events);
        assert!(matches!(events[0], Event::Zoom(f) if (f - 1.1).abs() < 1e-4));
        assert!(matches!(events[1], Event::Zoom(f) if (f - 1.02).abs() < 1e-4), "a pinch's small steps stay as they are");
        assert!(matches!(events[2], Event::MouseWheel { .. }));
        assert!(matches!(events[3], Event::MouseWheel { .. }), "Ctrl + Alt stays the Alt zoom");
    }
}
