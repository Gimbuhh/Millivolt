//! Settings tabs, the Safety summary (what is active now and what happens at the next sign-in),
//! the Safe Mode explanation, settings backup and the driver-change notice.

use gpui::{AnyElement, Context, Div, div, prelude::*, px};
use millivolt_desktop_core::core::DesktopStateSnapshot;
use millivolt_shared::{ActiveTuningState, SafeModeReason, SafetyState, ServiceState};

use crate::theme::{
    AMBER, AMBER_TEXT, CORAL, CORAL_SOFT, c, faint, line_strong, mint, muted, text,
};
use crate::tuning::{profile_settings, resolve_profile_title};
use crate::view::MainView;
use crate::widgets::{Btn, banner, banner_text, button_sm, grouped, row};

/// The four Settings sections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Safety,
    GamesSensors,
    Controls,
}

impl SettingsTab {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::General, "General"),
        (Self::Safety, "Safety"),
        (Self::GamesSensors, "Games & sensors"),
        (Self::Controls, "Controls"),
    ];
}

/// What the GPU runs now: a headline and a detail line.
pub fn active_now(svc: &ServiceState, title: impl Fn(&str) -> String) -> (String, String) {
    let in_safe_mode = matches!(svc.safety, SafetyState::SafeMode { .. });
    if matches!(svc.active_tuning, ActiveTuningState::ApplyMismatch { .. }) {
        return (
            "Unconfirmed".into(),
            if in_safe_mode {
                "Safe Mode is on, but the Stock reset wasn't confirmed".into()
            } else {
                "The GPU didn't confirm the last change".into()
            },
        );
    }
    if in_safe_mode {
        return ("Stock".into(), "Safe Mode is on".into());
    }
    match &svc.active_tuning {
        ActiveTuningState::Stock => ("Stock".into(), "Factory settings".into()),
        ActiveTuningState::SessionActive { profile_id } => (
            title(profile_id.as_str()),
            svc.session_profile
                .as_ref()
                .map(profile_settings)
                .filter(|s| !s.is_empty())
                .map_or_else(|| "Until reboot".into(), |s| format!("Until reboot · {s}")),
        ),
        ActiveTuningState::DailyActive { profile_id } => (
            title(profile_id.as_str()),
            svc.daily_profile
                .as_ref()
                .map(profile_settings)
                .filter(|s| !s.is_empty())
                .map_or_else(|| "Every day".into(), |s| format!("Every day · {s}")),
        ),
        ActiveTuningState::ApplyMismatch { .. } => unreachable!(),
    }
}

/// What the service applies at the next sign-in, and why.
pub fn next_boot(svc: &ServiceState, title: impl Fn(&str) -> String) -> (String, String) {
    let stock = |why: String| ("Stock".to_owned(), why);
    if matches!(svc.safety, SafetyState::SafeMode { .. }) {
        return stock("Safe Mode is on".into());
    }
    let Some(daily) = &svc.daily_profile else {
        return stock("No everyday profile".into());
    };
    let name = title(daily.id.as_str());
    if svc.daily_paused {
        return stock(format!("Undervolt is off. {name} stays saved"));
    }
    if !svc.auto_apply.enabled {
        return stock("Apply at sign-in is off".into());
    }
    let when = match svc.auto_apply.logon_delay_s {
        0 => "At sign-in".to_owned(),
        s => format!("{s} s after sign-in"),
    };
    (name, when)
}

/// Why Safe Mode is on, in plain words.
pub fn safe_mode_reason(reason: &SafeModeReason, profile: Option<&str>) -> String {
    match reason {
        SafeModeReason::Manual => "You turned on Safe Mode.".into(),
        SafeModeReason::CrashThresholdExceeded {
            unclean_stops,
            driver_resets,
        } => {
            let mut parts = Vec::new();
            if *driver_resets > 0 {
                parts.push(plural(
                    *driver_resets,
                    "graphics driver reset",
                    "graphics driver resets",
                ));
            }
            if *unclean_stops > 0 {
                parts.push(plural(
                    *unclean_stops,
                    "unexpected shutdown",
                    "unexpected shutdowns",
                ));
            }
            let what = if parts.is_empty() {
                "Crashes".to_owned()
            } else {
                capitalize(&parts.join(" and "))
            };
            match profile {
                Some(p) => format!(
                    "{what} happened within a day while {p} was in use. The cause is unknown."
                ),
                None => {
                    format!("{what} happened within a day of everyday use. The cause is unknown.")
                }
            }
        }
    }
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map(|f| f.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

fn title_for(s: &DesktopStateSnapshot) -> impl Fn(&str) -> String + '_ {
    move |id| {
        millivolt_shared::ProfileId::new(id)
            .map(|id| resolve_profile_title(Some(&id), s))
            .unwrap_or_else(|_| id.to_owned())
    }
}

fn summary_cell(label: &'static str, headline: String, detail: String, tone: u32) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(150.))
        .gap(px(3.))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(c(faint()))
                .child(label.to_uppercase()),
        )
        .child(div().text_size(px(19.)).text_color(c(tone)).child(headline))
        .child(
            div()
                .text_size(px(12.))
                .text_color(c(muted()))
                .child(detail),
        )
}

impl MainView {
    /// **Active now** beside **Next boot** at the top of the Safety tab.
    pub(crate) fn render_safety_summary(&self) -> Option<Div> {
        let s = &self.snapshot;
        let Some(svc) = s.service_state.as_ref().filter(|_| s.service_connected) else {
            let (_, title, body) = crate::widgets::service_unavailable_text(s);
            return Some(banner(CORAL).child(banner_text(
                title,
                format!("{body} Until then, Millivolt can't confirm the GPU settings or what happens at sign-in."),
                CORAL_SOFT,
            )));
        };
        let title = title_for(s);
        let (now, now_detail) = active_now(svc, &title);
        let (next, next_detail) = next_boot(svc, &title);
        let tone = |name: &str| {
            if name == "Unconfirmed" {
                AMBER
            } else if name == "Stock" {
                text()
            } else {
                mint()
            }
        };
        let summary_card = crate::widgets::group()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(18.))
            .px(px(16.))
            .py(px(14.))
            .child(summary_cell(
                "Active now",
                now.clone(),
                now_detail,
                tone(&now),
            ))
            .child(div().w(px(1.)).self_stretch().bg(line_strong()))
            .child(summary_cell(
                "Next boot",
                next.clone(),
                next_detail,
                tone(&next),
            ));
        if let Some(ref reason) = svc.tdr_monitoring_error {
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(banner(AMBER).child(banner_text(
                        "Driver-reset monitoring is unavailable",
                        format!(
                            "{reason}. Automatic everyday apply is paused until monitoring recovers. Reset to Stock still works."
                        ),
                        AMBER_TEXT,
                    )))
                    .child(summary_card),
            );
        }
        Some(summary_card)
    }

    /// Safe Mode: why it is on, what happens at sign-in, and how to leave it.
    pub(crate) fn render_safe_mode_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let s = &self.snapshot;
        let svc = s.service_state.as_ref()?;
        let SafetyState::SafeMode { reason, profile } = &svc.safety else {
            return None;
        };
        let title = title_for(s);
        let name = profile.as_ref().map(|p| title(p.as_str()));
        let can_act = s.service_connected && self.busy.is_none();
        let paused = name
            .clone()
            .or_else(|| svc.daily_profile.as_ref().map(|p| title(p.id.as_str())));
        let leave_note = match &paused {
            Some(p) => format!(
                "The GPU stays at Stock when you leave. {p} stays saved and paused until you turn Undervolt on."
            ),
            None => "The GPU stays at Stock when you leave.".into(),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(banner(CORAL).child(banner_text(
                    "Safe Mode is on",
                    safe_mode_reason(reason, name.as_deref()),
                    CORAL_SOFT,
                )))
                .child(grouped(vec![
                    row(
                        "At sign-in",
                        Some("Nothing is applied. Tuning and tests are blocked until you leave Safe Mode.".into()),
                        div(),
                    )
                    .into_any_element(),
                    row(
                        "Leave Safe Mode",
                        Some(leave_note.into()),
                        button_sm(
                            "leave-safe",
                            "Leave Safe Mode",
                            Btn::Secondary,
                            can_act,
                            cx.listener(|this, _, _, cx| {
                                this.run_action(
                                    "clear-safe",
                                    Some("Safe Mode is off. Your GPU stays at Stock"),
                                    cx,
                                    |core| {
                                        core.clear_safe_mode()
                                            .map(|_| ())
                                            .map_err(|e| e.to_string())
                                    },
                                );
                            }),
                        ),
                    )
                    .into_any_element(),
                ])),
        )
    }

    /// The notice shown on Tuning and in Settings after the NVIDIA driver changed.
    pub(crate) fn render_driver_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let change = self.snapshot.driver_change.as_ref()?;
        Some(
            banner(AMBER)
                .child(banner_text(
                    "The graphics driver changed",
                    format!(
                        "Driver {} replaced {}. Profiles and results were checked on the earlier driver. Run a stress test before you rely on your everyday profile.",
                        change.current, change.previous
                    ),
                    AMBER_TEXT,
                ))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(button_sm(
                            "driver-stress",
                            "Stress test",
                            Btn::Secondary,
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.switch_tab(crate::view::NavTab::StressTest, cx)
                            }),
                        ))
                        .child(button_sm(
                            "driver-dismiss",
                            "Dismiss",
                            Btn::Secondary,
                            true,
                            cx.listener(|this, _, _, cx| {
                                let r = this.core.acknowledge_driver();
                                this.local_result(r, cx);
                            }),
                        )),
                )
                .into_any_element(),
        )
    }

    /// **Backup and restore** on the General tab.
    pub(crate) fn render_backup(&self, cx: &mut Context<Self>) -> Div {
        let mut rows = vec![
            row(
                "Back up settings",
                Some(
                    "Saves profiles, favorites, revisions, Auto-tune history, themes, overlay \
                     layouts and shortcuts to a file you choose. Automatic tuning and Safe Mode \
                     aren't included."
                        .into(),
                ),
                button_sm(
                    "backup-save",
                    "Back up",
                    Btn::Secondary,
                    self.busy.is_none(),
                    cx.listener(|this, _, window, cx| {
                        this.save_backup(crate::view::hwnd_of(window), cx)
                    }),
                ),
            )
            .into_any_element(),
            row(
                "Restore a backup",
                Some(
                    "Shows what changes first. Saved profiles are never replaced, and no GPU \
                     settings are applied."
                        .into(),
                ),
                button_sm(
                    "backup-restore",
                    "Restore",
                    Btn::Secondary,
                    self.busy.is_none() && self.profile_import.is_none(),
                    cx.listener(|this, _, window, cx| {
                        this.pick_restore(crate::view::hwnd_of(window), cx)
                    }),
                ),
            )
            .into_any_element(),
        ];
        if let Some(preview) = self.import_preview_note() {
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(14.))
                    .py(px(12.))
                    .child(preview)
                    .child(self.profile_backup_buttons(cx))
                    .into_any_element(),
            );
        }
        grouped(rows)
    }

    fn save_backup(&mut self, owner: isize, cx: &mut Context<Self>) {
        let suggested = self.core.default_backup_path();
        self.pick_save_path(
            owner,
            suggested,
            "Millivolt backups (*.json)",
            cx,
            |this, path, cx| this.export_result(this.core.export_settings_backup(&path), cx),
        );
    }

    fn pick_restore(&mut self, owner: isize, cx: &mut Context<Self>) {
        self.pick_json_file(
            owner,
            "Millivolt backups (*.json)",
            "Restore",
            cx,
            |this, path, cx| {
                match this.core.preview_import(&path) {
                    Ok(preview) => {
                        this.toast_error = None;
                        this.profile_import = Some(preview);
                    }
                    Err(e) => this.toast_error = Some(e),
                }
                cx.notify();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{
        AutoApplySettings, CurveSpec, GpuSelector, MemorySpec, ProfileId, StorageHealth,
        TuningProfile,
    };

    fn svc() -> ServiceState {
        ServiceState {
            active_tuning: ActiveTuningState::Stock,
            daily_profile: None,
            auto_apply: AutoApplySettings {
                enabled: true,
                logon_delay_s: 20,
                on_resume: true,
            },
            safety: SafetyState::Normal,
            storage: StorageHealth::Healthy,
            unclean_stops_24h: 0,
            driver_resets_24h: 0,
            pending_reboot: false,
            component_activity: None,
            last_driver_reset_unix_s: None,
            previous_boot_clean: None,
            reference_curve_stored: false,
            daily_incidents: None,
            session_profile: None,
            daily_paused: false,
            daily_paused_by_reset: false,
            file_recovery: Vec::new(),
            tuning_revision: 1,
            tdr_monitoring_error: None,
        }
    }

    fn eff() -> TuningProfile {
        TuningProfile {
            id: ProfileId::new("eff").unwrap(),
            name: "Efficiency".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 820,
                mhz_at_max: Some(2700),
            },
            memory: MemorySpec::Stock,
        }
    }

    fn name(id: &str) -> String {
        if id == "eff" {
            "Efficiency".into()
        } else {
            id.into()
        }
    }

    #[test]
    fn next_boot_explains_every_reason_the_gpu_stays_at_stock() {
        let mut s = svc();
        assert_eq!(next_boot(&s, name).1, "No everyday profile");
        s.daily_profile = Some(eff());
        assert_eq!(
            next_boot(&s, name),
            ("Efficiency".into(), "20 s after sign-in".into())
        );
        s.auto_apply.logon_delay_s = 0;
        assert_eq!(next_boot(&s, name).1, "At sign-in");
        s.auto_apply.enabled = false;
        assert_eq!(
            next_boot(&s, name),
            ("Stock".into(), "Apply at sign-in is off".into())
        );
        s.daily_paused = true;
        assert_eq!(
            next_boot(&s, name).1,
            "Undervolt is off. Efficiency stays saved"
        );
        s.safety = SafetyState::SafeMode {
            reason: SafeModeReason::Manual,
            profile: None,
        };
        assert_eq!(
            next_boot(&s, name),
            ("Stock".into(), "Safe Mode is on".into())
        );
    }

    #[test]
    fn active_now_separates_temporary_everyday_and_unconfirmed_settings() {
        let mut s = svc();
        assert_eq!(active_now(&s, name).0, "Stock");
        s.active_tuning = ActiveTuningState::SessionActive {
            profile_id: ProfileId::new("eff").unwrap(),
        };
        assert!(active_now(&s, name).1.starts_with("Until reboot"));
        s.active_tuning = ActiveTuningState::DailyActive {
            profile_id: ProfileId::new("eff").unwrap(),
        };
        s.daily_profile = Some(eff());
        let (headline, detail) = active_now(&s, name);
        assert_eq!(headline, "Efficiency");
        assert!(detail.starts_with("Every day · "), "{detail}");
        s.active_tuning = ActiveTuningState::ApplyMismatch {
            profile_id: ProfileId::new("eff").unwrap(),
            detail: "read-back".into(),
        };
        assert_eq!(active_now(&s, name).0, "Unconfirmed");
        s.safety = SafetyState::SafeMode {
            reason: SafeModeReason::Manual,
            profile: None,
        };
        let (headline, detail) = active_now(&s, name);
        assert_eq!(headline, "Unconfirmed");
        assert!(detail.contains("Safe Mode"), "{detail}");
    }

    #[test]
    fn safe_mode_reason_names_the_incidents_without_claiming_a_cause() {
        let reason = SafeModeReason::CrashThresholdExceeded {
            unclean_stops: 1,
            driver_resets: 1,
        };
        assert_eq!(
            safe_mode_reason(&reason, Some("Efficiency")),
            "1 graphics driver reset and 1 unexpected shutdown happened within a day while \
             Efficiency was in use. The cause is unknown."
        );
        assert_eq!(
            safe_mode_reason(&SafeModeReason::Manual, None),
            "You turned on Safe Mode."
        );
    }
}
