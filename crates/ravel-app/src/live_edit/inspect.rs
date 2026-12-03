// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The UI element tree of one Ravel window for the live-edit door.
//!
//! gpui records, for the frame it drew last, a flat table of
//! `debug_selector` name -> rectangle (window coordinates, points). Ravel
//! names nest with `/` (`timeline/toolbar/timecode`), so the hierarchy comes
//! from the names, and [`clipped`] checks each rectangle against its nearest
//! named ancestor's.
//!
//! The table is filled by debug builds only: a release build records
//! nothing, so its tree is empty (the reply says which build answered).

use serde_json::{Value, json};

/// A rectangle in window points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One named element.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub selector: String,
    pub bounds: Rect,
}

/// How far an element reaches past each edge of its ancestor, in points
/// (0 where it stays inside).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Overflow {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

/// An element that is not inside its nearest named ancestor.
#[derive(Debug, Clone, PartialEq)]
pub struct Clipped {
    pub selector: String,
    pub ancestor: String,
    pub overflow: Overflow,
}

impl Element {
    pub fn to_json(&self) -> Value {
        let b = self.bounds;
        json!({"selector": self.selector,
               "bounds": {"x": b.x, "y": b.y, "width": b.width, "height": b.height}})
    }
}

impl Clipped {
    pub fn to_json(&self) -> Value {
        let o = self.overflow;
        json!({"selector": self.selector, "ancestor": self.ancestor,
               "overflow": {"top": o.top, "right": o.right, "bottom": o.bottom, "left": o.left}})
    }
}

/// Float noise from layout rounding, in points; smaller overflow is not one.
pub const TOLERANCE: f32 = 0.5;

/// The nearest ancestor of `selector` that is in `elements`: `a/b/c` looks
/// for `a/b`, then `a`, skipping names nothing was recorded under.
fn nearest_ancestor<'a>(selector: &str, elements: &'a [Element]) -> Option<&'a Element> {
    let mut prefix = selector;
    while let Some((head, _)) = prefix.rsplit_once('/') {
        if let Some(found) = elements.iter().find(|e| e.selector == head) {
            return Some(found);
        }
        prefix = head;
    }
    None
}

/// The elements that reach more than [`TOLERANCE`] past their nearest named
/// ancestor, sorted by selector.
pub fn clipped(elements: &[Element]) -> Vec<Clipped> {
    let mut out: Vec<Clipped> = elements
        .iter()
        .filter_map(|el| {
            let anc = nearest_ancestor(&el.selector, elements)?;
            let (c, a) = (el.bounds, anc.bounds);
            let overflow = Overflow {
                top: a.y - c.y,
                right: (c.x + c.width) - (a.x + a.width),
                bottom: (c.y + c.height) - (a.y + a.height),
                left: a.x - c.x,
            };
            let past = |v: f32| if v > TOLERANCE { v } else { 0.0 };
            let overflow = Overflow {
                top: past(overflow.top),
                right: past(overflow.right),
                bottom: past(overflow.bottom),
                left: past(overflow.left),
            };
            (overflow.top + overflow.right + overflow.bottom + overflow.left > 0.0).then(|| {
                Clipped {
                    selector: el.selector.clone(),
                    ancestor: anc.selector.clone(),
                    overflow,
                }
            })
        })
        .collect();
    out.sort_by(|a, b| a.selector.cmp(&b.selector));
    out
}

/// The elements of `window`'s last frame, sorted by selector.
pub fn elements(window: &gpui::Window) -> Vec<Element> {
    let mut out: Vec<Element> = window
        .debug_bounds()
        .map(|(selector, b)| Element {
            selector: selector.to_owned(),
            bounds: Rect {
                x: f32::from(b.origin.x),
                y: f32::from(b.origin.y),
                width: f32::from(b.size.width),
                height: f32::from(b.size.height),
            },
        })
        .collect();
    out.sort_by(|a, b| a.selector.cmp(&b.selector));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(selector: &str, x: f32, y: f32, width: f32, height: f32) -> Element {
        Element {
            selector: selector.into(),
            bounds: Rect {
                x,
                y,
                width,
                height,
            },
        }
    }

    #[test]
    fn a_child_past_the_bottom_edge_is_reported_with_the_amount() {
        let found = clipped(&[
            el("timeline/toolbar/timecode", 4.0, 30.0, 92.0, 22.0),
            el("timeline/toolbar/timecode/input", 4.0, 30.0, 92.0, 24.0),
        ]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].selector, "timeline/toolbar/timecode/input");
        assert_eq!(found[0].ancestor, "timeline/toolbar/timecode");
        assert_eq!(
            found[0].overflow,
            Overflow {
                top: 0.0,
                right: 0.0,
                bottom: 2.0,
                left: 0.0
            }
        );
    }

    #[test]
    fn a_child_inside_its_ancestor_is_not_reported() {
        assert!(
            clipped(&[
                el("a", 0.0, 0.0, 10.0, 10.0),
                el("a/b", 0.0, 0.0, 10.0, 10.0)
            ])
            .is_empty()
        );
        // No ancestor at all: nothing to compare with.
        assert!(clipped(&[el("a/b", 50.0, 50.0, 10.0, 10.0)]).is_empty());
    }

    #[test]
    fn an_unrecorded_parent_is_skipped_for_the_nearest_recorded_one() {
        // `a/b` was never recorded, so `a/b/c` is judged against `a`.
        let found = clipped(&[
            el("a", 0.0, 0.0, 10.0, 10.0),
            el("a/b/c", -3.0, 0.0, 14.0, 10.0),
        ]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].ancestor, "a");
        assert_eq!(found[0].overflow.left, 3.0);
        assert_eq!(found[0].overflow.right, 1.0);
        // A name that merely starts with another is not its child.
        assert!(clipped(&[el("a", 0.0, 0.0, 1.0, 1.0), el("ab", 5.0, 5.0, 9.0, 9.0)]).is_empty());
    }

    #[test]
    fn overflow_within_the_tolerance_is_noise() {
        let inside = TOLERANCE;
        let past = TOLERANCE + 0.25;
        assert!(
            clipped(&[
                el("a", 0.0, 0.0, 10.0, 10.0),
                el("a/b", 0.0, 0.0, 10.0, 10.0 + inside)
            ])
            .is_empty()
        );
        assert_eq!(
            clipped(&[
                el("a", 0.0, 0.0, 10.0, 10.0),
                el("a/b", 0.0, 0.0, 10.0, 10.0 + past)
            ])
            .len(),
            1
        );
    }
}
