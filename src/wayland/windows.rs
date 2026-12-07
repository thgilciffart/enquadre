//! Window geometry from compositors that expose it through their local IPC.

use super::capture::OutputLayout;
use crate::protocol::Rect;
use serde_json::Value;
use std::{cmp::Reverse, env, process::Command, sync::mpsc, thread};

type LogicalRect = [f64; 4];

/// Start the query alongside screencopy. Missing IPC or an unsupported compositor leaves
/// region and whole-output capture available.
pub(super) fn snapshot(layout: &[OutputLayout]) -> mpsc::Receiver<Vec<LogicalRect>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let provider: Option<fn() -> Option<Vec<LogicalRect>>> =
        if env::var_os("MANGO_INSTANCE_SIGNATURE").is_some() {
            Some(mango)
        } else if env::var_os("SWAYSOCK").is_some() {
            Some(sway)
        } else if env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            Some(hyprland)
        } else {
            None
        };
    if let Some(provider) = provider {
        thread::spawn(move || {
            let _ = sender.send(provider().unwrap_or_default());
        });
    } else if env::var_os("NIRI_SOCKET").is_some() {
        let origins: Vec<_> = layout
            .iter()
            .map(|out| (out.name.clone(), out.logical))
            .collect();
        thread::spawn(move || {
            let _ = sender.send(niri(&origins).unwrap_or_default());
        });
    }
    receiver
}

fn query(program: &str, args: &[&str]) -> Option<Value> {
    let reply = Command::new(program).args(args).output().ok()?;
    reply
        .status
        .success()
        .then(|| serde_json::from_slice(&reply.stdout).ok())
        .flatten()
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> Option<LogicalRect> {
    (width > 0.0 && height > 0.0).then_some([x, y, x + width, y + height])
}

fn object_rect(window: &Value) -> Option<LogicalRect> {
    rect(
        window["x"].as_f64()?,
        window["y"].as_f64()?,
        window["width"].as_f64()?,
        window["height"].as_f64()?,
    )
}

fn mango() -> Option<Vec<LogicalRect>> {
    let reply = query("mmsg", &["get", "all-clients"])?;
    let mut windows: Vec<_> = reply["clients"]
        .as_array()?
        .iter()
        .filter(|w| {
            w["is_visible"] == true
                && w["is_minimized"] != true
                && w["is_swallowedby"] != true
                && (w["is_group"] != true || w["is_group_focus"] == true)
        })
        .collect();
    windows.sort_by_key(|w| {
        (
            w["is_overlay"] != true,
            w["is_fullscreen"] != true,
            w["is_floating"] != true,
            w["is_focused"] != true,
        )
    });
    Some(windows.into_iter().filter_map(object_rect).collect())
}

fn sway() -> Option<Vec<LogicalRect>> {
    let tree = query("swaymsg", &["-r", "-t", "get_tree"])?;
    let mut windows = Vec::new();
    sway_windows(&tree, &mut windows);
    Some(windows)
}

fn sway_windows(node: &Value, windows: &mut Vec<LogicalRect>) {
    if node["name"] == "__i3"
        || node["name"] == "__i3_scratch"
        || (node["type"] == "output" && node["active"] == false)
    {
        return;
    }
    if node["visible"] == true
        && (node["pid"].is_number() || node["window"].is_number() || node["app_id"].is_string())
    {
        windows.extend(object_rect(&node["rect"]));
    }
    for kind in ["floating_nodes", "nodes"] {
        let Some(children) = node[kind].as_array() else {
            continue;
        };
        let focus = node["focus"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut children: Vec<_> = children.iter().collect();
        children.sort_by_key(|child| {
            focus
                .iter()
                .position(|id| id == &child["id"])
                .unwrap_or(usize::MAX)
        });
        for child in children {
            sway_windows(child, windows);
        }
    }
}

fn hyprland() -> Option<Vec<LogicalRect>> {
    let monitors = query("hyprctl", &["-j", "monitors"])?;
    let monitors = monitors.as_array()?;
    let clients = query("hyprctl", &["-j", "clients"])?;
    let mut windows: Vec<_> = clients
        .as_array()?
        .iter()
        .filter(|w| {
            w["mapped"] == true
                && w["hidden"] != true
                && monitors.iter().any(|m| {
                    if m["id"] != w["monitor"] {
                        return false;
                    }
                    let workspace = &w["workspace"]["id"];
                    w["pinned"] == true
                        || m["activeWorkspace"]["id"] == *workspace
                        || (workspace.as_i64().is_some_and(|id| id < 0)
                            && m["specialWorkspace"]["id"] == *workspace)
                })
        })
        .collect();
    windows.sort_by_key(|w| {
        (
            !w["workspace"]["id"].as_i64().is_some_and(|id| id < 0),
            !w["fullscreen"].as_i64().is_some_and(|mode| mode > 0),
            w["floating"] != true,
            w["focusHistoryID"].as_u64().unwrap_or(u64::MAX),
        )
    });
    Some(
        windows
            .into_iter()
            .filter_map(|w| {
                rect(
                    w["at"][0].as_f64()?,
                    w["at"][1].as_f64()?,
                    w["size"][0].as_f64()?,
                    w["size"][1].as_f64()?,
                )
            })
            .collect(),
    )
}

fn niri(outputs: &[(String, (i32, i32, i32, i32))]) -> Option<Vec<LogicalRect>> {
    let workspaces = query("niri", &["msg", "--json", "workspaces"])?;
    let workspaces = workspaces.as_array()?;
    let reply = query("niri", &["msg", "--json", "windows"])?;
    let mut windows: Vec<_> = reply.as_array()?.iter().collect();
    windows.sort_by_key(|w| {
        (
            w["is_floating"] != true,
            w["is_focused"] != true,
            Reverse(w["focus_timestamp"]["secs"].as_u64()),
            Reverse(w["focus_timestamp"]["nanos"].as_u64()),
        )
    });
    Some(
        windows
            .into_iter()
            .filter_map(|window| {
                let workspace = workspaces
                    .iter()
                    .find(|ws| ws["is_active"] == true && ws["id"] == window["workspace_id"])?;
                let output = workspace["output"].as_str()?;
                let &(_, (x, y, width, height)) =
                    outputs.iter().find(|(name, _)| name == output)?;
                let layout = &window["layout"];
                let position = &layout["tile_pos_in_workspace_view"];
                let size = &layout["tile_size"];
                let [left, top, right, bottom] = rect(
                    position[0].as_f64()?,
                    position[1].as_f64()?,
                    size[0].as_f64()?,
                    size[1].as_f64()?,
                )?;
                // Off-screen columns can have coordinates past the output's edge. They are not
                // visible on a neighboring monitor.
                let (x, y) = (f64::from(x), f64::from(y));
                let (left, top) = (left.max(0.0), top.max(0.0));
                let (right, bottom) = (right.min(f64::from(width)), bottom.min(f64::from(height)));
                rect(x + left, y + top, right - left, bottom - top)
            })
            .collect(),
    )
}

/// Convert from desktop logical coordinates to pixels in a single screenshot.
pub(super) fn output_targets(
    windows: &[LogicalRect],
    (x, y, width, height): (i32, i32, i32, i32),
    (pw, ph): (u32, u32),
) -> Vec<Rect> {
    let full = [0, 0, pw as i32, ph as i32];
    if width <= 0 || height <= 0 {
        return vec![full];
    }
    let scaled = |edge: f64, origin: i32, span: i32, pixels: u32| {
        let offset = (edge - f64::from(origin)).clamp(0.0, f64::from(span));
        (offset * f64::from(pixels) / f64::from(span)).round() as i32
    };
    let mut targets: Vec<_> = windows
        .iter()
        .filter_map(|&[left, top, right, bottom]| {
            let clip = [
                scaled(left, x, width, pw),
                scaled(top, y, height, ph),
                scaled(right, x, width, pw),
                scaled(bottom, y, height, ph),
            ];
            (clip[0] < clip[2] && clip[1] < clip[3]).then_some(clip)
        })
        .collect();
    targets.push(full);
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_clipped_and_scaled_per_output_in_original_order() {
        let windows = [
            [-1100., 190., -900., 370.],
            [-800., 300., -400., 500.],
            [10., 500., 50., 550.],
        ];
        let targets = output_targets(&windows, (-1000, 200, 1000, 800), (1250, 1000));
        assert_eq!(
            targets,
            [[0, 0, 125, 213], [250, 125, 750, 375], [0, 0, 1250, 1000]]
        );
    }

    #[test]
    fn sway_lists_visible_floating_windows_before_tiled_windows() {
        let tree = serde_json::json!({
            "nodes": [
                { "id": 1, "visible": false, "app_id": "hidden",
                  "rect": { "x": 0, "y": 0, "width": 1000, "height": 1000 } },
                { "id": 2, "visible": true, "app_id": "tiled",
                  "rect": { "x": 0, "y": 0, "width": 500, "height": 500 } }
            ],
            "floating_nodes": [
                { "id": 3, "visible": true, "pid": 321,
                  "rect": { "x": 25, "y": 25, "width": 100, "height": 100 } }
            ]
        });
        let mut windows = Vec::new();
        sway_windows(&tree, &mut windows);
        assert_eq!(windows, [[25., 25., 125., 125.], [0., 0., 500., 500.]]);
    }
}
