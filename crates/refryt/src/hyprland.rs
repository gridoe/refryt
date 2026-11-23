//! Hyprland on Wayland: hide the app's own window to the tray and bring it back, through
//! `hyprctl` and a dedicated special workspace.
//!
//! Wayland has no hidden window, and Hyprland — like Sway — ignores minimise requests entirely:
//! `ViewportCommand::Minimized(true)` leaves the window mapped and visible, so enabling "Hide to
//! tray on close" vetoed the close button without hiding the window, and tray Show/Hide had no
//! visible effect.
//!
//! Hyprland's own answer to a scratchpad is a named special workspace (`special:refryt`):
//! `movetoworkspacesilent special:refryt,<window>` takes the window off the current workspace
//! without switching focus to the special workspace, and moving it back to the active workspace
//! with `focuswindow` brings it back focused on whichever workspace the user is currently on.
//! This runs only for a native Wayland window on Hyprland: under XWayland the window hides with
//! `Visible(false)` like any other X11 one.
//!
//! Where `hyprctl` cannot run at all (not on `PATH`, or inside a Flatpak sandbox without access
//! to the Hyprland socket), [`handles_hiding`] says no and the caller keeps the minimise
//! best-effort, as before. A single call that fails after that is logged at debug level and
//! changes nothing.

use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};

use anyhow::{Context, Result};

/// Dedicated special workspace holding the hidden window, kept separate from the user's own
/// `special` / `special:magic` scratchpad.
const HIDDEN_WORKSPACE: &str = "special:refryt";

/// Whether this session is Hyprland's, where `hyprctl` can move the window.
fn is_hyprland() -> bool {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some_and(|sig| !sig.is_empty())
        || std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| {
            desktop
                .split(':')
                .any(|d| d.eq_ignore_ascii_case("hyprland"))
        })
}

/// Whether hiding to the tray goes through a special workspace here: a native Wayland window
/// (`wayland`) on Hyprland, with a `hyprctl` that can reach the compositor.
pub fn handles_hiding(wayland: bool) -> bool {
    wayland && is_hyprland() && available()
}

/// Whether `hyprctl` runs and can reach Hyprland from this process at all. Asked once: the
/// answer cannot change while the app runs.
fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        std::process::Command::new("hyprctl")
            .arg("version")
            .output()
            .is_ok_and(|out| out.status.success())
    })
}

/// Hide this process's window to the tray (`true`), or bring it back focused (`false`).
/// Returns at once: the calls go to one worker thread in order, so a quick hide and show cannot
/// land the wrong way round. A failure is logged at debug level only, since off Hyprland it is
/// expected.
pub fn set_hidden(hidden: bool) {
    static WORKER: OnceLock<Sender<bool>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = channel::<bool>();
        std::thread::spawn(move || {
            // Moving a fullscreen window to a special workspace drops fullscreen, so remember
            // what it had on the way in and put it back on the way out.
            let mut left = HiddenState::default();
            while let Ok(hidden) = rx.recv() {
                let result = if hidden {
                    hide(&mut left)
                } else {
                    let back = std::mem::take(&mut left);
                    show(back)
                };
                if let Err(e) = result {
                    tracing::debug!(error = %format!("{e:#}"), hidden, "hyprland: no window change");
                }
            }
        });
        tx
    });
    let _ = worker.send(hidden);
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct HiddenState {
    /// Hyprland fullscreen mode (`0` = none, `1` = maximize, `2` = fullscreen, `3` = both).
    fullscreen: u64,
    fullscreen_client: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Client {
    address: Option<String>,
    in_hidden_workspace: bool,
    state: HiddenState,
}

fn hide(left: &mut HiddenState) -> Result<()> {
    let pid = std::process::id();
    let client = read_client(pid);
    if client.as_ref().is_some_and(|c| c.in_hidden_workspace) {
        return Ok(());
    }
    *left = client.as_ref().map(|c| c.state.clone()).unwrap_or_default();
    let sel = selector(client.as_ref().and_then(|c| c.address.as_deref()), pid);
    hyprctl(&["dispatch", "movetoworkspacesilent", &hide_arg(&sel)])
}

fn show(back: HiddenState) -> Result<()> {
    let pid = std::process::id();
    let client = read_client(pid);
    let sel = selector(client.as_ref().and_then(|c| c.address.as_deref()), pid);
    let hidden = client.as_ref().is_none_or(|c| c.in_hidden_workspace);
    let workspace = if hidden {
        read_active_workspace()
    } else {
        None
    };
    let batch = show_batch(&sel, hidden, workspace.as_deref(), &back);
    hyprctl(&["--batch", &batch])
}

/// Prefer the window's exact address when `clients -j` reported one; fall back to `pid:<pid>` so
/// the move still works if the query failed.
fn selector(address: Option<&str>, pid: u32) -> String {
    match address.filter(|a| !a.is_empty()) {
        Some(addr) => format!("address:{addr}"),
        None => format!("pid:{pid}"),
    }
}

fn hide_arg(selector: &str) -> String {
    format!("{HIDDEN_WORKSPACE},{selector}")
}

/// Build the `hyprctl --batch` command that brings the window back and focuses it.
///
/// When the window is sitting in [`HIDDEN_WORKSPACE`] (or its workspace could not be read), move
/// it to the active workspace first, focus it, and restore any fullscreen state it left with.
/// When it is already visible on a regular workspace (for example, the user pulled it out by
/// hand or launched a second instance), just focus it where it is.
fn show_batch(
    selector: &str,
    hidden: bool,
    active_workspace: Option<&str>,
    back: &HiddenState,
) -> String {
    let mut cmds = Vec::with_capacity(3);
    if hidden && let Some(ws) = active_workspace {
        cmds.push(format!("dispatch movetoworkspacesilent {ws},{selector}"));
    }
    cmds.push(format!("dispatch focuswindow {selector}"));
    if hidden && back.fullscreen != 0 {
        cmds.push(format!(
            "dispatch fullscreenstate {} {}",
            back.fullscreen, back.fullscreen_client
        ));
    }
    cmds.join(" ; ")
}

fn hyprctl(args: &[&str]) -> Result<()> {
    let out = std::process::Command::new("hyprctl")
        .args(args)
        .output()
        .context("could not run hyprctl")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        anyhow::bail!("hyprctl refused the window change: {detail}");
    }
    Ok(())
}

fn read_client(pid: u32) -> Option<Client> {
    let out = std::process::Command::new("hyprctl")
        .args(["clients", "-j"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    find_client(&json, pid)
}

fn read_active_workspace() -> Option<String> {
    let out = std::process::Command::new("hyprctl")
        .args(["activeworkspace", "-j"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    active_workspace_target(&json)
}

/// Find this process's window in `hyprctl clients -j`.
fn find_client(clients: &serde_json::Value, pid: u32) -> Option<Client> {
    let list = clients.as_array()?;
    let entry = list
        .iter()
        .find(|c| c.get("pid").and_then(|p| p.as_u64()) == Some(u64::from(pid)))?;
    let address = entry
        .get("address")
        .and_then(|a| a.as_str())
        .filter(|a| !a.is_empty())
        .map(str::to_owned);
    let in_hidden_workspace = entry
        .get("workspace")
        .and_then(|w| w.get("name"))
        .and_then(|n| n.as_str())
        == Some(HIDDEN_WORKSPACE);
    let (fullscreen, fullscreen_client) = parse_fullscreen(entry);
    Some(Client {
        address,
        in_hidden_workspace,
        state: HiddenState {
            fullscreen,
            fullscreen_client,
        },
    })
}

/// Read Hyprland's fullscreen state from a client entry. Hyprland 0.42+ uses numeric
/// `fullscreen` / `fullscreenClient` (`0` = none, `1` = maximize, `2` = fullscreen, `3` = both);
/// older versions used boolean `fullscreen` with `fullscreenMode` (`0` = fullscreen, `1` = maximize).
fn parse_fullscreen(entry: &serde_json::Value) -> (u64, u64) {
    match entry.get("fullscreen") {
        Some(v) if v.is_u64() => {
            let internal = v.as_u64().unwrap_or(0);
            let client = entry
                .get("fullscreenClient")
                .and_then(|c| c.as_u64())
                .unwrap_or(internal);
            (internal, client)
        }
        Some(v) if v.as_bool() == Some(true) => {
            let mode = match entry.get("fullscreenMode").and_then(|m| m.as_u64()) {
                Some(1) => 1,
                _ => 2,
            };
            (mode, mode)
        }
        _ => (0, 0),
    }
}

/// Turn `hyprctl activeworkspace -j` into a workspace argument for `movetoworkspacesilent`.
/// Numbered workspaces use their positive id; named workspaces (negative id) use `name:<name>`.
fn active_workspace_target(workspace: &serde_json::Value) -> Option<String> {
    if let Some(id) = workspace.get("id").and_then(|v| v.as_i64())
        && id > 0
    {
        return Some(id.to_string());
    }
    let name = workspace
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|n| !n.is_empty() && !n.starts_with("special:"))?;
    Some(format!("name:{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_x11_window_never_goes_through_hyprland() {
        assert!(!handles_hiding(false));
    }

    #[test]
    fn selector_prefers_address_and_falls_back_to_pid() {
        assert_eq!(
            selector(Some("0x55a1b2c3d4e0"), 4242),
            "address:0x55a1b2c3d4e0"
        );
        assert_eq!(selector(Some(""), 4242), "pid:4242");
        assert_eq!(selector(None, 4242), "pid:4242");
    }

    #[test]
    fn find_client_matches_only_our_pid_and_reads_fullscreen() {
        let clients = serde_json::json!([
            {
                "address": "0x111",
                "pid": 7,
                "workspace": {"id": 1, "name": "1"},
                "fullscreen": 2,
                "fullscreenClient": 2
            },
            {
                "address": "0x222",
                "pid": 42,
                "workspace": {"id": -98, "name": "special:refryt"},
                "fullscreen": 0,
                "fullscreenClient": 0
            },
            {
                "address": "0x333",
                "pid": 99,
                "workspace": {"id": 2, "name": "2"},
                "fullscreen": true,
                "fullscreenMode": 0
            }
        ]);
        let ours = find_client(&clients, 42).expect("finds our pid");
        assert_eq!(ours.address.as_deref(), Some("0x222"));
        assert!(ours.in_hidden_workspace);
        assert_eq!(ours.state, HiddenState::default());

        let legacy = find_client(&clients, 99).expect("finds legacy bool fullscreen");
        assert!(!legacy.in_hidden_workspace);
        assert_eq!(
            legacy.state,
            HiddenState {
                fullscreen: 2,
                fullscreen_client: 2
            }
        );

        assert!(find_client(&clients, 1234).is_none());
    }

    #[test]
    fn active_workspace_target_handles_numbered_named_and_special() {
        assert_eq!(
            active_workspace_target(&serde_json::json!({"id": 3, "name": "3"})).as_deref(),
            Some("3")
        );
        assert_eq!(
            active_workspace_target(&serde_json::json!({"id": -1337, "name": "music"})).as_deref(),
            Some("name:music")
        );
        assert_eq!(
            active_workspace_target(&serde_json::json!({"id": -98, "name": "special:refryt"})),
            None
        );
    }

    #[test]
    fn hide_and_show_commands_move_between_special_and_active_workspaces() {
        assert_eq!(hide_arg("address:0x222"), "special:refryt,address:0x222");
        assert_eq!(
            show_batch("address:0x222", true, Some("2"), &HiddenState::default()),
            "dispatch movetoworkspacesilent 2,address:0x222 ; dispatch focuswindow address:0x222"
        );
        assert_eq!(
            show_batch(
                "address:0x222",
                true,
                Some("name:music"),
                &HiddenState {
                    fullscreen: 2,
                    fullscreen_client: 2
                }
            ),
            "dispatch movetoworkspacesilent name:music,address:0x222 ; dispatch focuswindow address:0x222 ; dispatch fullscreenstate 2 2"
        );
        // Already visible on a regular workspace: focus it without moving it off its workspace.
        assert_eq!(
            show_batch("address:0x222", false, Some("2"), &HiddenState::default()),
            "dispatch focuswindow address:0x222"
        );
    }
}
