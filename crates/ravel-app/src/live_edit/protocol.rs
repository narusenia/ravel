// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The line protocol of the live-edit socket: pure functions, no I/O, no GPUI.
//!
//! One line of JSON in, one line of JSON out:
//!
//! ```text
//! -> {"id": 1, "ops": [{"op": "add_composition", ...}]}
//! <- {"id": 1, "ok": {"created": [{"kind": "composition", "id": 3}]}}
//! <- {"id": 1, "error": {"code": "layer-not-found", "index": 0, "message": "..."}}
//! ```
//!
//! A read asks for the document instead of changing it:
//!
//! ```text
//! -> {"id": 2, "read": "document"}
//! <- {"id": 2, "ok": {"project_path": "/p/a.ravprj" | null, "document": "<RON text>"}}
//! ```
//!
//! A capture saves a screenshot of the app's main window as a PNG; it too
//! changes nothing. `target` is `"window"` (the only one so far; a request
//! kind to extend, not a flag):
//!
//! ```text
//! -> {"id": 3, "capture": {"target": "window", "path": "/abs/shot.png"}}
//! <- {"id": 3, "ok": {"path": "/abs/shot.png", "width": 2880, "height": 1800}}
//! <- {"id": 3, "error": {"code": "unsupported-platform", ...}}
//! ```
//!
//! An inspection lists the named UI elements of the main window (selector and
//! rectangle in window points, from the last frame drawn) and those that reach
//! past their nearest named ancestor. Only a debug build records names:
//! `debug_build` says which kind answered, and a release build's list is empty.
//!
//! ```text
//! -> {"id": 5, "inspect": {"target": "window"}}
//! <- {"id": 5, "ok": {"debug_build": true,
//!      "elements": [{"selector": "timeline", "bounds": {"x": 0, "y": 0, "width": 9, "height": 9}}],
//!      "clipped": [{"selector": "timeline/toolbar/timecode/input", "ancestor": "timeline/toolbar/timecode",
//!                   "overflow": {"top": 0, "right": 0, "bottom": 2, "left": 0}}]}}
//! ```

use ravel_core::edit::{Applied, BatchError, Created, EditOp};
use serde_json::{Value, json};

/// The longest request line accepted, in bytes. A bound on what one
/// connection can make the process buffer.
pub const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

/// What a request asks for.
#[derive(Debug)]
pub enum Action {
    Edit(Vec<EditOp>),
    /// A copy of the open document; changes nothing.
    ReadDocument,
    /// A PNG of the main window written to `path` (absolute); changes nothing.
    CaptureWindow {
        path: std::path::PathBuf,
    },
    /// The named UI elements of the main window and the ones that spill out
    /// of their parent; changes nothing.
    InspectWindow,
}

/// A well-formed request.
#[derive(Debug)]
pub struct Request {
    /// Echoed back untouched; any JSON.
    pub id: Value,
    pub action: Action,
}

impl Request {
    /// The operations an edit carries; none for a read.
    pub fn ops(&self) -> &[EditOp] {
        match &self.action {
            Action::Edit(ops) => ops,
            Action::ReadDocument | Action::CaptureWindow { .. } | Action::InspectWindow => &[],
        }
    }
}

/// One response line (without the newline).
fn error_line(id: &Value, code: &str, index: Option<usize>, message: &str) -> String {
    json!({"id": id, "error": {"code": code, "index": index, "message": message}}).to_string()
}

/// A `bad-request` response line saying why.
pub fn bad_request(message: &str) -> String {
    error_line(&Value::Null, "bad-request", None, message)
}

/// The request `line` holds, or the response line that refuses it.
pub fn parse_request(line: &str) -> Result<Request, String> {
    let bad = |e: String| bad_request(&e);
    let mut value: Value = serde_json::from_str(line).map_err(|e| bad(e.to_string()))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| bad("the request must be a JSON object".into()))?;
    let id = object.remove("id").unwrap_or(Value::Null);
    if let Some(read) = object.remove("read") {
        return match read.as_str() {
            Some("document") => Ok(Request {
                id,
                action: Action::ReadDocument,
            }),
            _ => Err(bad("`read` must be \"document\"".into())),
        };
    }
    if let Some(capture) = object.remove("capture") {
        return parse_capture(&capture).map(|path| Request {
            id,
            action: Action::CaptureWindow { path },
        });
    }
    if let Some(inspect) = object.remove("inspect") {
        return match inspect.get("target").and_then(Value::as_str) {
            Some("window") => Ok(Request {
                id,
                action: Action::InspectWindow,
            }),
            _ => Err(bad("`inspect.target` must be \"window\"".into())),
        };
    }
    let ops = object
        .remove("ops")
        .ok_or_else(|| bad("missing field `ops`".into()))?;
    let ops = serde_json::from_value(ops).map_err(|e| bad(format!("ops: {e}")))?;
    Ok(Request {
        id,
        action: Action::Edit(ops),
    })
}

fn parse_capture(capture: &Value) -> Result<std::path::PathBuf, String> {
    if !matches!(capture.get("target"), None | Some(Value::String(_)))
        || capture
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or("window")
            != "window"
    {
        return Err(bad_request("`capture.target` must be \"window\""));
    }
    let path = capture
        .get("path")
        .and_then(Value::as_str)
        .map(std::path::PathBuf::from)
        .ok_or_else(|| bad_request("`capture.path` must be a string"))?;
    if !path.is_absolute() {
        return Err(bad_request("`capture.path` must be an absolute path"));
    }
    Ok(path)
}

/// The response to a capture.
pub fn capture_response(id: &Value, path: &std::path::Path, width: u32, height: u32) -> String {
    json!({"id": id, "ok": {"path": path.to_string_lossy(), "width": width, "height": height}})
        .to_string()
}

/// The response to an inspection.
pub fn inspect_response(
    id: &Value,
    elements: &[super::inspect::Element],
    clipped: &[super::inspect::Clipped],
) -> String {
    json!({"id": id, "ok": {
        "debug_build": cfg!(debug_assertions),
        "elements": elements.iter().map(super::inspect::Element::to_json).collect::<Vec<_>>(),
        "clipped": clipped.iter().map(super::inspect::Clipped::to_json).collect::<Vec<_>>(),
    }})
    .to_string()
}

/// The response when a capture could not be made.
pub fn capture_failed(id: &Value, code: &str, message: &str) -> String {
    error_line(id, code, None, message)
}

/// The response to a read: the document as RON text (the persistence format,
/// so numbers and ids survive where JSON would not) and where the project
/// lives, which the reader needs to resolve relative asset paths.
pub fn read_response(id: &Value, project_path: Option<&std::path::Path>, document: &str) -> String {
    let project_path = project_path.map(|p| p.to_string_lossy());
    json!({"id": id, "ok": {"project_path": project_path, "document": document}}).to_string()
}

/// The response when the document could not be written out.
pub fn read_failed(id: &Value, message: &str) -> String {
    error_line(id, "read-failed", None, message)
}

/// The index of the first operation that removes something, if any.
///
/// Removal waits for the user's confirmation. `Disconnect` is let through:
/// one undo brings the edge back (`EditOp::is_destructive` is a
/// classification, not this condition).
pub fn first_removal(ops: &[EditOp]) -> Option<usize> {
    ops.iter().position(|op| {
        matches!(
            op,
            EditOp::RemoveComposition { .. }
                | EditOp::RemoveLayer { .. }
                | EditOp::RemoveNode { .. }
        )
    })
}

/// The response when the user declined the removal (or did not answer).
pub fn confirmation_denied(id: &Value, index: usize) -> String {
    error_line(
        id,
        "confirmation-denied",
        Some(index),
        "the user did not approve the removal; the document is unchanged",
    )
}

/// The response when the document changed while the user was being asked.
pub fn document_changed(id: &Value) -> String {
    error_line(
        id,
        "document-changed",
        None,
        "the document changed while waiting for confirmation; nothing was applied",
    )
}

/// The success response for an applied batch.
pub fn ok_response(id: &Value, applied: &Applied) -> String {
    let created: Vec<Value> = applied
        .created
        .iter()
        .map(|c| match c {
            Created::Composition(id) => json!({"kind": "composition", "id": id}),
            Created::Layer(id) => json!({"kind": "layer", "id": id}),
            Created::Node(id) => json!({"kind": "node", "id": id}),
            Created::Edge(id) => json!({"kind": "edge", "id": id}),
        })
        .collect();
    json!({"id": id, "ok": {"created": created}}).to_string()
}

/// The failure response for a refused batch.
pub fn batch_error_response(id: &Value, err: &BatchError) -> String {
    error_line(
        id,
        err.error.code(),
        Some(err.index),
        &err.error.to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ravel_core::edit::{CompRef, NetworkPath};
    use ravel_core::id::{CompId, LayerId};

    fn parsed(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn a_request_keeps_its_id_and_ops() {
        let req = parse_request(
            r#"{"id": {"n": 7}, "ops": [{"op": "add_layer", "comp": 1, "template": "solid"}]}"#,
        );
        let req = match req {
            Ok(req) => req,
            Err(line) => panic!("refused: {line}"),
        };
        assert_eq!(req.id, json!({"n": 7}));
        assert_eq!(req.ops().len(), 1);
    }

    #[test]
    fn a_read_request_has_no_ops_and_only_one_kind() {
        let req = parse_request(r#"{"id": 3, "read": "document"}"#).unwrap();
        assert!(matches!(req.action, Action::ReadDocument));
        assert!(req.ops().is_empty());
        // Anything else under `read` is refused rather than read as an edit.
        let refused = parsed(&parse_request(r#"{"id": 3, "read": "all"}"#).unwrap_err());
        assert_eq!(refused["error"]["code"], "bad-request");
    }

    #[test]
    fn a_capture_request_needs_an_absolute_path_and_the_window_target() {
        // Absolute on every platform (`/t/a.png` is not on Windows).
        let abs = std::env::temp_dir().join("a.png");
        let line = json!({"id": 4, "capture": {"path": abs}}).to_string();
        let req = parse_request(&line).unwrap();
        assert!(req.ops().is_empty());
        match req.action {
            Action::CaptureWindow { path } => assert_eq!(path, abs),
            other => panic!("{other:?}"),
        }
        for line in [
            json!({"capture": {"path": "rel.png"}}),
            json!({"capture": {}}),
            json!({"capture": {"target": "panel", "path": abs}}),
            json!({"capture": {"target": false, "path": abs}}),
            json!({"capture": abs}),
        ]
        .map(|v| v.to_string())
        {
            let line = line.as_str();
            let refused = parsed(&parse_request(line).unwrap_err());
            assert_eq!(refused["error"]["code"], "bad-request", "{line}");
        }
        let ok = parsed(&capture_response(
            &json!(4),
            std::path::Path::new("/t/a.png"),
            2,
            3,
        ));
        assert_eq!(
            (ok["ok"]["width"].as_u64(), ok["ok"]["height"].as_u64()),
            (Some(2), Some(3))
        );
    }

    #[test]
    fn an_inspect_request_needs_the_window_target() {
        let req = parse_request(r#"{"id": 5, "inspect": {"target": "window"}}"#).unwrap();
        assert!(req.ops().is_empty());
        assert!(matches!(req.action, Action::InspectWindow));
        for line in [
            r#"{"inspect": {}}"#,
            r#"{"inspect": {"target": "panel"}}"#,
            r#"{"inspect": "window"}"#,
        ] {
            let refused = parsed(&parse_request(line).unwrap_err());
            assert_eq!(refused["error"]["code"], "bad-request", "{line}");
        }
        let element = super::super::inspect::Element {
            selector: "a".into(),
            bounds: super::super::inspect::Rect {
                x: 0.0,
                y: 1.0,
                width: 2.0,
                height: 3.0,
            },
        };
        let ok = parsed(&inspect_response(&json!(5), &[element], &[]));
        assert_eq!(ok["ok"]["elements"][0]["selector"], "a");
        assert_eq!(ok["ok"]["elements"][0]["bounds"]["height"], 3.0);
        assert_eq!(ok["ok"]["clipped"], json!([]));
        assert_eq!(ok["ok"]["debug_build"], cfg!(debug_assertions));
    }

    #[test]
    fn broken_or_misshapen_requests_are_bad_requests_with_a_null_id() {
        for line in ["not json", r#"{"id": 1}"#, r#"{"ops": [{"op": "nope"}]}"#] {
            let response = parsed(&parse_request(line).unwrap_err());
            assert_eq!(response["id"], Value::Null, "{line}");
            assert_eq!(response["error"]["code"], "bad-request", "{line}");
        }
    }

    #[test]
    fn only_removals_are_held_back() {
        let comp = CompRef::Id(CompId::new(1));
        let add = EditOp::AddLayer {
            comp: comp.clone(),
            template: "solid".into(),
            alias: None,
        };
        let remove = EditOp::RemoveComposition { comp };
        assert_eq!(first_removal(std::slice::from_ref(&add)), None);
        assert_eq!(first_removal(&[add, remove]), Some(1));
    }

    #[test]
    fn a_denial_names_its_code_and_index() {
        let response = parsed(&confirmation_denied(&json!("a"), 2));
        assert_eq!(response["id"], "a");
        assert_eq!(response["error"]["code"], "confirmation-denied");
        assert_eq!(response["error"]["index"], 2);
    }

    /// Animation and shell edits are undoable, so they never wait for the user.
    #[test]
    fn keyframe_and_layer_edits_are_not_held_back() {
        use ravel_core::composition::ShellProperty;
        use ravel_core::edit::{ChannelTarget, LayerRef};
        let comp = CompRef::Id(CompId::new(1));
        let layer = LayerRef::Id(LayerId::new(1));
        let ops = [
            EditOp::SetKeyframes {
                target: ChannelTarget::Shell {
                    comp: comp.clone(),
                    layer: layer.clone(),
                    property: ShellProperty::Opacity,
                },
                component: 0,
                keys: vec![],
            },
            EditOp::ClearAnimation {
                target: ChannelTarget::Shell {
                    comp: comp.clone(),
                    layer: layer.clone(),
                    property: ShellProperty::Opacity,
                },
                component: 0,
                value: 1.0,
            },
            EditOp::SetExpression {
                target: ChannelTarget::Shell {
                    comp: comp.clone(),
                    layer: layer.clone(),
                    property: ShellProperty::Rotation,
                },
                component: 0,
                expression: "frame".into(),
            },
            serde_json::from_value(json!({"op": "set_layer", "comp": 1, "layer": 1, "name": "x"}))
                .unwrap(),
        ];
        assert_eq!(first_removal(&ops), None);
    }

    #[test]
    fn disconnect_is_not_held_back() {
        let op = EditOp::Disconnect {
            path: NetworkPath::layer(CompId::new(1), LayerId::new(1)).into(),
            edge: ravel_core::id::EdgeId::new(1),
        };
        assert!(op.is_destructive());
        assert_eq!(first_removal(&[op]), None);
    }
}
