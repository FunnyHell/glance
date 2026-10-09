//! Translating egui input into binding triggers.

use eframe::egui::{self, Event, Modifiers, MouseWheelUnit, PointerButton};
use glance_core::bindings::{Action, BindingMap, Input, Mods, MouseButton, Trigger};

/// Wheel distance (in points) that counts as one notch for touchpads.
const POINTS_PER_NOTCH: f32 = 50.0;

pub fn mods_of(m: Modifiers) -> Mods {
    Mods {
        ctrl: m.command || m.ctrl,
        shift: m.shift,
        alt: m.alt,
    }
}

pub fn button_of(b: PointerButton) -> MouseButton {
    match b {
        PointerButton::Primary => MouseButton::Left,
        PointerButton::Secondary => MouseButton::Right,
        PointerButton::Middle => MouseButton::Middle,
        PointerButton::Extra1 => MouseButton::Back,
        PointerButton::Extra2 => MouseButton::Forward,
    }
}

/// Accumulates fractional wheel deltas (touchpads) into whole notches.
#[derive(Default)]
pub struct WheelAccumulator {
    acc: f32,
}

impl WheelAccumulator {
    /// Adds a delta (positive = up) and returns whole notches.
    pub fn add(&mut self, notches: f32) -> i32 {
        // Direction change resets the remainder so reversing feels immediate.
        if self.acc != 0.0 && self.acc.signum() != notches.signum() {
            self.acc = 0.0;
        }
        self.acc += notches;
        let whole = self.acc.trunc();
        self.acc -= whole;
        whole as i32
    }
}

/// Key and wheel triggers of this frame.
pub struct FrameTriggers {
    pub keys: Vec<Trigger>,
    /// (trigger, notches) for the wheel; the trigger already has the direction.
    pub wheel: Vec<Trigger>,
}

/// Collects key presses and wheel notches. Keys are skipped while a text field has focus.
pub fn collect(ctx: &egui::Context, wheel: &mut WheelAccumulator, wheel_allowed: bool) -> FrameTriggers {
    let typing = ctx.egui_wants_keyboard_input();
    let mut keys = Vec::new();
    let mut wheel_triggers = Vec::new();
    ctx.input(|i| {
        for ev in &i.events {
            match ev {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if !typing => {
                    keys.push(Trigger::with(mods_of(*modifiers), Input::Key(key.name().to_string())));
                }
                // Side buttons (back / forward) act anywhere in the window, like in a browser.
                Event::PointerButton {
                    button: button @ (PointerButton::Extra1 | PointerButton::Extra2),
                    pressed: true,
                    modifiers,
                    ..
                } => keys.push(Trigger::with(mods_of(*modifiers), Input::Click(button_of(*button)))),
                Event::MouseWheel {
                    unit, delta, modifiers, ..
                } if wheel_allowed => {
                    let y = if delta.y != 0.0 { delta.y } else { delta.x };
                    let notches = match unit {
                        MouseWheelUnit::Point => y / POINTS_PER_NOTCH,
                        MouseWheelUnit::Line => y,
                        MouseWheelUnit::Page => y * 3.0,
                    };
                    let n = wheel.add(notches);
                    let input = if n > 0 { Input::WheelUp } else { Input::WheelDown };
                    for _ in 0..n.unsigned_abs() {
                        wheel_triggers.push(Trigger::with(mods_of(*modifiers), input.clone()));
                    }
                }
                _ => {}
            }
        }
    });
    FrameTriggers {
        keys,
        wheel: wheel_triggers,
    }
}

/// Key presses of this frame (skipped while a text field has focus).
pub fn collect_keys(ctx: &egui::Context) -> Vec<Trigger> {
    if ctx.egui_wants_keyboard_input() {
        return Vec::new();
    }
    ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|ev| match ev {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some(Trigger::with(mods_of(*modifiers), Input::Key(key.name().to_string()))),
                Event::PointerButton {
                    button: button @ (PointerButton::Extra1 | PointerButton::Extra2),
                    pressed: true,
                    modifiers,
                    ..
                } => Some(Trigger::with(mods_of(*modifiers), Input::Click(button_of(*button)))),
                _ => None,
            })
            .collect()
    })
}

/// Actions triggered by mouse buttons on a response (clicks, double clicks).
pub fn pointer_actions(resp: &egui::Response, map: &BindingMap, mods: Mods) -> Vec<Action> {
    let mut out = Vec::new();
    for b in [PointerButton::Primary, PointerButton::Secondary, PointerButton::Middle] {
        if resp.double_clicked_by(b) {
            out.extend_from_slice(map.lookup(&Trigger::with(mods, Input::DoubleClick(button_of(b)))));
        } else if resp.clicked_by(b) && b == PointerButton::Middle {
            out.extend_from_slice(map.lookup(&Trigger::with(mods, Input::Click(button_of(b)))));
        }
    }
    out
}

/// Turns triggers into actions using a binding map.
pub fn actions_for(triggers: &[Trigger], map: &BindingMap) -> Vec<(Action, Trigger)> {
    let mut out = Vec::new();
    for t in triggers {
        for a in map.lookup(t) {
            out.push((*a, t.clone()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulator_counts_whole_notches() {
        let mut w = WheelAccumulator::default();
        assert_eq!(w.add(0.4), 0);
        assert_eq!(w.add(0.4), 0);
        assert_eq!(w.add(0.4), 1);
        assert_eq!(w.add(-0.5), 0);
        assert_eq!(w.add(-0.6), -1);
        assert_eq!(w.add(3.0), 3);
    }
}
