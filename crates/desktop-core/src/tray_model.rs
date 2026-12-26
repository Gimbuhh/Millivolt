//! UI-agnostic tray model shared by every desktop shell: tooltip text, the right-click menu
//! entries, and the action each menu item performs.

use std::sync::Arc;

use millivolt_shared::{GpuSelector, MAX_FAVORITE_PROFILES, OverlayVisibilityMode, SafetyState};
use millivolt_win32::tray_menu::TrayMenuEntry;
use tracing::warn;

use crate::core::{AppCore, StateSyncSummary};

pub const ID_SHOW: u32 = 1;
pub const ID_STATUS: u32 = 2;
pub const ID_RESET: u32 = 3;
pub const ID_SKIP_AUTO: u32 = 4;
pub const ID_TOGGLE_OVERLAY: u32 = 5;
pub const ID_CYCLE_PRESET: u32 = 6;
pub const ID_QUIT: u32 = 7;
/// Greyed "Favorites" heading above the starred profiles.
pub const ID_FAVORITES_HEADING: u32 = 8;
/// "Updates ready to install" (only while vetted updates wait for a click).
pub const ID_UPDATES: u32 = 9;
/// "Abort benchmark" / "Stop stress test" (only while one runs; restores the previous settings).
pub const ID_ABORT_BENCH: u32 = 10;
/// Toggle **Tuning only** mode (stops game detection, frame monitoring, capture and the overlay).
pub const ID_TUNING_ONLY: u32 = 11;
/// Favorite slot `n` (0-based) is menu id `ID_FAVORITE_BASE + n`.
pub const ID_FAVORITE_BASE: u32 = 100;

/// What the shell must do after a menu choice that the backend cannot handle by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayShellAction {
    None,
    OpenWindow,
    /// Open the window on the Updates page.
    OpenUpdates,
    Quit,
}

/// Longest profile name shown in the tray before it is shortened with an ellipsis.
/// Fits all built-in and Auto-tune names (e.g. "Auto-tuned 10 (Performance)") while keeping
/// the popup menu and the 127-char Windows tray tooltip (`NOTIFYICONDATAW.szTip`) bounded.
const MAX_PROFILE_LABEL_CHARS: usize = 48;

/// One-line status for the tray menu (greyed line under the header) and tooltip.
pub fn tray_status_text(summary: &StateSyncSummary) -> String {
    if !summary.service_connected {
        if summary.stress_active {
            return "Stress test running".into();
        }
        if summary.capture_active {
            return "Benchmark running".into();
        }
        return "Status unknown".into();
    }
    if !summary.profile_known {
        return if matches!(summary.safety, SafetyState::SafeMode { .. }) {
            "Safe mode · Unconfirmed".into()
        } else {
            "Settings unconfirmed".into()
        };
    }
    match &summary.safety {
        SafetyState::SafeMode { .. } => "Safe mode · GPU at stock".into(),
        SafetyState::AutoApplyPending { seconds_left } => {
            format!("Applying everyday profile in {seconds_left} s")
        }
        SafetyState::Normal if summary.stress_active => "Stress test running".into(),
        SafetyState::Normal if summary.capture_active => "Benchmark running".into(),
        SafetyState::Normal => match (&summary.active_profile, &summary.active_profile_label) {
            (Some(_), Some(label)) => format!("Undervolt on · {}", shorten(label)),
            (Some(_), None) => "Undervolt on".into(),
            (None, _) => "Stock".into(),
        },
    }
}

pub fn tray_tooltip_for_summary(summary: &StateSyncSummary) -> String {
    format!("Millivolt · {}", tray_status_text(summary))
}

fn shorten(label: &str) -> String {
    if label.chars().count() <= MAX_PROFILE_LABEL_CHARS {
        return label.to_string();
    }
    let mut out: String = label.chars().take(MAX_PROFILE_LABEL_CHARS - 1).collect();
    out.push('…');
    out
}

pub fn tray_menu_entries(summary: &StateSyncSummary) -> Vec<TrayMenuEntry> {
    let item = |id: u32, label: String, enabled: bool| TrayMenuEntry::Item { id, label, enabled };
    let pending = matches!(summary.safety, SafetyState::AutoApplyPending { .. });
    let skip_label = match summary.safety {
        SafetyState::AutoApplyPending { seconds_left } => {
            format!("Skip auto-apply this time ({seconds_left}s)")
        }
        _ => "Skip auto-apply this time".into(),
    };
    let overlay_label = match summary.overlay_visibility_mode {
        OverlayVisibilityMode::Off => "Turn overlay on",
        _ => "Turn overlay off",
    };
    let mut entries = vec![
        TrayMenuEntry::AppHeader {
            id: ID_SHOW,
            label: "Millivolt".into(),
        },
        item(ID_STATUS, tray_status_text(summary), false),
        TrayMenuEntry::Separator,
    ];
    if summary.capture_active {
        let label = if summary.stress_active {
            "Stop stress test"
        } else {
            "Abort benchmark"
        };
        entries.push(item(ID_ABORT_BENCH, label.into(), true));
        entries.push(TrayMenuEntry::Separator);
    }
    if summary.updates_waiting > 0 {
        let label = match summary.updates_waiting {
            1 => "1 update ready to install…".to_string(),
            n => format!("{n} updates ready to install…"),
        };
        entries.push(item(ID_UPDATES, label, true));
        entries.push(TrayMenuEntry::Separator);
    }
    if !summary.favorites.is_empty() {
        let safe_mode = matches!(summary.safety, SafetyState::SafeMode { .. });
        // Listed inline rather than in a submenu: the tray sits at the screen's right edge, so a
        // submenu opens to the left while Windows still draws its arrow pointing right.
        entries.push(item(ID_FAVORITES_HEADING, "Favorites".into(), false));
        entries.extend(summary.favorites.iter().map(|f| TrayMenuEntry::Check {
            id: ID_FAVORITE_BASE + f.slot as u32,
            label: shorten(&f.label),
            checked: summary.profile_known
                && summary.active_profile.as_ref() == Some(&f.profile_id),
            enabled: summary.service_connected && !safe_mode,
        }));
        entries.push(TrayMenuEntry::Separator);
    }
    entries.extend([
        // Always available on every surface, so the card can always go back to stock.
        item(ID_RESET, "Reset GPU to stock".into(), true),
        item(ID_SKIP_AUTO, skip_label, pending),
        TrayMenuEntry::Separator,
        item(
            ID_TOGGLE_OVERLAY,
            overlay_label.into(),
            !summary.tuning_only,
        ),
        item(ID_CYCLE_PRESET, "Next overlay layout".into(), true),
        TrayMenuEntry::Separator,
        TrayMenuEntry::Check {
            id: ID_TUNING_ONLY,
            label: "Tuning only".into(),
            checked: summary.tuning_only,
            enabled: !summary.capture_active,
        },
        TrayMenuEntry::Separator,
        item(ID_QUIT, "Quit".into(), true),
    ]);
    entries
}

/// Run the backend side of a menu choice and tell the shell what (if anything) it must do.
pub fn handle_tray_menu_choice(core: &Arc<AppCore>, id: u32) -> TrayShellAction {
    match id {
        id if (ID_FAVORITE_BASE..ID_FAVORITE_BASE + MAX_FAVORITE_PROFILES as u32).contains(&id) => {
            core.apply_favorite_in_background((id - ID_FAVORITE_BASE) as usize);
            TrayShellAction::None
        }
        ID_SHOW => TrayShellAction::OpenWindow,
        ID_UPDATES => TrayShellAction::OpenUpdates,
        ID_ABORT_BENCH => {
            core.abort_benchmark();
            TrayShellAction::None
        }
        ID_RESET => {
            let core = Arc::clone(core);
            let _ = std::thread::Builder::new()
                .name("millivolt-tray-reset".into())
                .spawn(move || {
                    if let Err(err) = core.reset_to_stock(GpuSelector::Index(0)) {
                        warn!(error = %err, "tray Reset GPU to Stock failed");
                    }
                });
            TrayShellAction::None
        }
        ID_SKIP_AUTO => {
            let core = Arc::clone(core);
            let _ = std::thread::Builder::new()
                .name("millivolt-tray-skip".into())
                .spawn(move || {
                    if let Err(err) = core.skip_next_auto_apply() {
                        warn!(error = %err, "tray Skip Auto-Apply failed");
                    }
                });
            TrayShellAction::None
        }
        ID_TOGGLE_OVERLAY => {
            core.toggle_overlay();
            TrayShellAction::None
        }
        ID_CYCLE_PRESET => {
            core.cycle_overlay_preset();
            TrayShellAction::None
        }
        ID_TUNING_ONLY => {
            let next = !core.tuning_only();
            if let Err(err) = core.set_tuning_only(next) {
                warn!(error = %err, "tray Tuning only toggle failed");
            }
            TrayShellAction::None
        }
        ID_QUIT => TrayShellAction::Quit,
        _ => TrayShellAction::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{FavoriteEntry, TrayVisualState};
    use millivolt_shared::ProfileId;

    fn summary(profile: Option<(&str, &str)>, safety: SafetyState) -> StateSyncSummary {
        StateSyncSummary {
            tuning_only: false,
            overlay_visible: true,
            overlay_visibility_mode: OverlayVisibilityMode::InGamesOnly,
            active_overlay_preset_id: "classic-compact".into(),
            active_overlay_preset_name: "Classic compact".into(),
            profile_known: true,
            service_connected: true,
            active_profile: profile.and_then(|(id, _)| ProfileId::new(id).ok()),
            active_profile_label: profile.map(|(_, label)| label.to_string()),
            capture_active: false,
            capture: None,
            capture_result: None,
            stress_active: false,
            safety,
            tray_state: TrayVisualState::Stock,
            favorites: Vec::new(),
            updates_waiting: 0,
            profiles_rev: 0,
        }
    }

    #[test]
    fn updates_item_only_when_updates_wait_and_opens_the_updates_page() {
        let has_updates =
            |e: &TrayMenuEntry| matches!(e, TrayMenuEntry::Item { id, .. } if *id == ID_UPDATES);
        assert!(
            !tray_menu_entries(&summary(None, SafetyState::Normal))
                .iter()
                .any(has_updates)
        );
        let mut s = summary(None, SafetyState::Normal);
        s.updates_waiting = 2;
        let entries = tray_menu_entries(&s);
        assert_eq!(
            entries[3],
            TrayMenuEntry::Item {
                id: ID_UPDATES,
                label: "2 updates ready to install…".into(),
                enabled: true,
            }
        );
    }

    #[test]
    fn abort_item_only_while_a_benchmark_runs() {
        let is_abort = |e: &TrayMenuEntry| matches!(e, TrayMenuEntry::Item { id, .. } if *id == ID_ABORT_BENCH);
        assert!(
            !tray_menu_entries(&summary(None, SafetyState::Normal))
                .iter()
                .any(is_abort)
        );
        let mut s = summary(None, SafetyState::Normal);
        s.capture_active = true;
        assert_eq!(tray_status_text(&s), "Benchmark running");
        assert!(tray_menu_entries(&s).iter().any(is_abort));
    }

    #[test]
    fn status_uses_friendly_names_not_preset_ids() {
        let s = summary(
            Some(("rtx50-gddr7-power-2-moderate", "Balanced")),
            SafetyState::Normal,
        );
        assert_eq!(tray_status_text(&s), "Undervolt on · Balanced");
        assert_eq!(
            tray_tooltip_for_summary(&s),
            "Millivolt · Undervolt on · Balanced"
        );
        assert_eq!(
            tray_status_text(&summary(None, SafetyState::Normal)),
            "Stock"
        );
        assert_eq!(
            tray_status_text(&summary(
                None,
                SafetyState::AutoApplyPending { seconds_left: 12 }
            )),
            "Applying everyday profile in 12 s"
        );
    }

    #[test]
    fn long_custom_names_are_shortened() {
        let auto = summary(
            Some(("auto-tuned-1", "Auto-tuned 1 (Performance)")),
            SafetyState::Normal,
        );
        assert_eq!(
            tray_status_text(&auto),
            "Undervolt on · Auto-tuned 1 (Performance)"
        );

        let s = summary(
            Some((
                "my-profile",
                "A genuinely extra-long custom profile name that exceeds the tray menu cap",
            )),
            SafetyState::Normal,
        );
        let text = tray_status_text(&s);
        assert!(text.ends_with('…'), "{text}");
        assert!(
            text.chars().count() <= "Undervolt on · ".chars().count() + MAX_PROFILE_LABEL_CHARS
        );
    }

    #[test]
    fn menu_starts_with_the_app_header() {
        let entries = tray_menu_entries(&summary(None, SafetyState::Normal));
        assert_eq!(
            entries.first(),
            Some(&TrayMenuEntry::AppHeader {
                id: ID_SHOW,
                label: "Millivolt".into()
            })
        );
    }

    #[test]
    fn favorites_listed_only_when_starred_and_check_the_active_one() {
        let is_favorite = |e: &TrayMenuEntry| match e {
            TrayMenuEntry::Item { id, .. } => *id == ID_FAVORITES_HEADING,
            TrayMenuEntry::Check { id, .. } => *id >= ID_FAVORITE_BASE,
            _ => false,
        };
        let plain = tray_menu_entries(&summary(None, SafetyState::Normal));
        assert!(!plain.iter().any(is_favorite));

        let mut s = summary(
            Some(("rtx50-gddr7-power-2-moderate", "Balanced")),
            SafetyState::Normal,
        );
        s.favorites = vec![
            FavoriteEntry {
                slot: 0,
                profile_id: ProfileId::new("rtx50-gddr7-power-2-moderate").unwrap(),
                label: "Less heat · Balanced".into(),
            },
            FavoriteEntry {
                slot: 2,
                profile_id: ProfileId::new("rtx50-gddr7-deep-4-very-high").unwrap(),
                label: "Coolest · Max".into(),
            },
        ];
        let entries = tray_menu_entries(&s);
        // Header, status, separator, then the favorites block and its own separator.
        assert_eq!(
            &entries[3..7],
            &[
                TrayMenuEntry::Item {
                    id: ID_FAVORITES_HEADING,
                    label: "Favorites".into(),
                    enabled: false,
                },
                TrayMenuEntry::Check {
                    id: ID_FAVORITE_BASE,
                    label: "Less heat · Balanced".into(),
                    checked: true,
                    enabled: true,
                },
                TrayMenuEntry::Check {
                    id: ID_FAVORITE_BASE + 2,
                    label: "Coolest · Max".into(),
                    checked: false,
                    enabled: true,
                },
                TrayMenuEntry::Separator,
            ]
        );
    }

    #[test]
    fn tuning_only_entry_checks_and_disables_while_testing() {
        let find_tuning = |entries: &[TrayMenuEntry]| {
            entries
                .iter()
                .find(|e| matches!(e, TrayMenuEntry::Check { id, .. } if *id == ID_TUNING_ONLY))
                .cloned()
        };
        let mut s = summary(None, SafetyState::Normal);
        assert_eq!(
            find_tuning(&tray_menu_entries(&s)),
            Some(TrayMenuEntry::Check {
                id: ID_TUNING_ONLY,
                label: "Tuning only".into(),
                checked: false,
                enabled: true,
            })
        );
        s.tuning_only = true;
        let entries = tray_menu_entries(&s);
        assert_eq!(
            find_tuning(&entries),
            Some(TrayMenuEntry::Check {
                id: ID_TUNING_ONLY,
                label: "Tuning only".into(),
                checked: true,
                enabled: true,
            })
        );
        assert!(entries.iter().any(|e| matches!(
            e,
            TrayMenuEntry::Item {
                id: ID_TOGGLE_OVERLAY,
                enabled: false,
                ..
            }
        )));
        s.capture_active = true;
        assert_eq!(
            find_tuning(&tray_menu_entries(&s)),
            Some(TrayMenuEntry::Check {
                id: ID_TUNING_ONLY,
                label: "Tuning only".into(),
                checked: true,
                enabled: false,
            })
        );
    }

    #[test]
    fn tray_distinguishes_offline_and_unconfirmed_safe_mode() {
        let mut offline = summary(None, SafetyState::Normal);
        offline.service_connected = false;
        offline.profile_known = false;
        assert_eq!(tray_status_text(&offline), "Status unknown");

        let mut safe_unconfirmed = summary(
            None,
            SafetyState::SafeMode {
                reason: millivolt_shared::SafeModeReason::Manual,
                profile: None,
            },
        );
        safe_unconfirmed.profile_known = false;
        assert_eq!(
            tray_status_text(&safe_unconfirmed),
            "Safe mode · Unconfirmed"
        );

        let mut mismatch = summary(None, SafetyState::Normal);
        mismatch.profile_known = false;
        assert_eq!(tray_status_text(&mismatch), "Settings unconfirmed");
    }
}
