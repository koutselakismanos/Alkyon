//! The windows to be seen on a screen, in the order their keys are given out.

use super::{Wm, hex, hypr_json, hypr_outputs, text, which};
use serde_json::Value;

/// Less of a window than this on the screen, either way, doesn't count as seen.
const LEAST: f64 = 60.0;

/// A window on the screen and the part of it that is there, in layout coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct InView {
    pub id: u64,
    pub rect: (f64, f64, f64, f64),
}

/// The windows seen on the screen `output`: those of its workspace, and of the scratchpad shown
/// over it. In reading order: by where they start from the left, then from the top. Only Hyprland
/// says where windows are.
pub fn in_view(output: &str) -> Vec<InView> {
    if which() != Wm::Hyprland {
        return Vec::new();
    }
    let Some(monitor) = hypr_outputs().into_iter().find(|m| text(m, "name") == output) else { return Vec::new() };
    let clients = hypr_json("clients").and_then(|v| v.as_array().cloned()).unwrap_or_default();
    pick(&monitor, &clients)
}

fn pick(monitor: &Value, clients: &[Value]) -> Vec<InView> {
    let number = |v: &Value, key: &str| v.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let scale = number(monitor, "scale").max(0.1);
    let (mut width, mut height) = (number(monitor, "width") / scale, number(monitor, "height") / scale);
    if monitor.get("transform").and_then(Value::as_i64).unwrap_or(0) % 2 == 1 {
        std::mem::swap(&mut width, &mut height);
    }
    let (left, top) = (number(monitor, "x"), number(monitor, "y"));
    let workspace = |key: &str| monitor.get(key).map(|w| text(w, "name")).filter(|n| !n.is_empty());
    let mut found: Vec<((f64, f64), InView)> = Vec::new();
    // The scratchpad over the workspace, then the workspace under it.
    for name in ["specialWorkspace", "activeWorkspace"].into_iter().filter_map(workspace) {
        let mut here: Vec<&Value> = clients
            .iter()
            .filter(|c| c.get("mapped").and_then(Value::as_bool).unwrap_or(true) && !c.get("hidden").and_then(Value::as_bool).unwrap_or(false))
            .filter(|c| c.get("monitor").and_then(Value::as_i64) == monitor.get("id").and_then(Value::as_i64))
            .filter(|c| c.get("workspace").is_some_and(|w| text(w, "name") == name))
            .collect();
        // A maximized or fullscreen window hides the others of its workspace.
        let full = |c: &Value| c.get("fullscreen").and_then(Value::as_i64).unwrap_or(0) != 0;
        if here.iter().any(|c| full(c)) {
            here.retain(|c| full(c));
        }
        for c in here {
            let pair = |key: &str| {
                let a = c.get(key).and_then(Value::as_array)?;
                Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))
            };
            let (Some(id), Some((x, y)), Some((w, h))) = (hex(c), pair("at"), pair("size")) else { continue };
            let (x0, y0) = (x.max(left), y.max(top));
            let (w0, h0) = ((x + w).min(left + width) - x0, (y + h).min(top + height) - y0);
            if w0 >= LEAST && h0 >= LEAST {
                found.push(((x, y), InView { id, rect: (x0, y0, w0, h0) }));
            }
        }
    }
    found.sort_by(|a, b| a.0.0.total_cmp(&b.0.0).then(a.0.1.total_cmp(&b.0.1)).then(a.1.id.cmp(&b.1.id)));
    found.into_iter().map(|(_, w)| w).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn client(id: u64, workspace: &str, x: i64, y: i64, fullscreen: i64) -> Value {
        json!({ "address": format!("0x{id:x}"), "mapped": true, "hidden": false, "monitor": 0, "workspace": { "name": workspace }, "at": [x, y], "size": [400, 300], "fullscreen": fullscreen })
    }

    fn ids(monitor: &Value, clients: &[Value]) -> Vec<u64> {
        pick(monitor, clients).iter().map(|w| w.id).collect()
    }

    fn monitor(special: &str) -> Value {
        json!({ "id": 0, "x": 0, "y": 0, "width": 1600, "height": 1000, "scale": 1.0, "transform": 0, "activeWorkspace": { "name": "1" }, "specialWorkspace": { "name": special } })
    }

    #[test]
    fn windows_are_ordered_from_the_left_then_the_top_then_by_id() {
        let clients = [client(5, "1", 800, 0, 0), client(9, "1", 0, 500, 0), client(4, "1", 0, 0, 0), client(3, "1", 0, 0, 0), client(7, "2", 0, 0, 0)];
        assert_eq!(ids(&monitor(""), &clients), [3, 4, 9, 5]);
    }

    #[test]
    fn a_shown_scratchpad_counts_and_windows_off_the_screen_do_not() {
        let clients = [client(1, "1", 0, 0, 0), client(2, "special:scratchpad", 500, 100, 0), client(3, "special:minimized", 100, 100, 0), client(4, "1", 1580, 0, 0), client(5, "1", 1400, 0, 0)];
        assert_eq!(ids(&monitor(""), &clients), [1, 5]);
        assert_eq!(ids(&monitor("special:scratchpad"), &clients), [1, 2, 5]);
        assert_eq!(pick(&monitor(""), &clients)[1].rect, (1400.0, 0.0, 200.0, 300.0));
    }

    #[test]
    fn a_maximized_window_hides_its_workspace_but_not_the_scratchpad() {
        let clients = [client(1, "1", 0, 0, 0), client(2, "1", 0, 0, 1), client(3, "special:scratchpad", 500, 100, 0)];
        assert_eq!(ids(&monitor("special:scratchpad"), &clients), [2, 3]);
    }
}
