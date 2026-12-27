//! Settings page in four tabs: General (appearance, startup, backup and restore), Safety
//! (what is active now and at the next sign-in, everyday apply, crash protection and Safe Mode),
//! Games & sensors (Tuning only, game detection, CPU sensors) and Controls (keyboard shortcuts,
//! including the emergency reset, and Stream Deck).

mod safety;

pub use safety::SettingsTab;

use std::sync::{Arc, LazyLock};

use gpui::{
    AnyElement, Context, Div, Image, ImageFormat, Keystroke, SharedString, div, img, prelude::*, px,
};
use millivolt_shared::{
    AppAccent, AppTheme, ApplyMode, AutoApplySettings, CpuSensorBackendPreference, CpuSensorTier,
    HotkeyAction, HotkeyConfig, HotkeySpec, OverlayShortcut, OverlayVisibilityMode,
    PresentMonStatus, SafetyState,
};

use crate::slider::{Range, with_value};
use crate::theme::{
    AMBER, AMBER_TEXT, CORAL, CORAL_SOFT, SLATE, c, ca, cyan, faint, line, line_strong, mint,
    muted, text, text_soft, white,
};
use crate::tuning::resolve_profile_title;
use crate::view::{MainView, NavTab, SliderKey};
use crate::widgets::{
    Btn, ICO_HOST, badge, button_sm, centered_label, chip, grouped, ico_hover, icon_button, icons,
    keycaps, page_header, row, section_label, segmented, switch,
};

/// The bug report form. It opens in the browser; nothing is filled in or sent.
const BUG_REPORT_URL: &str =
    "https://github.com/Gimbuhh/Millivolt/issues/new?template=bug-report.yml";

pub const HOTKEY_ROWS: [(HotkeyAction, &str, &str); 7] = [
    (HotkeyAction::ToggleOverlay, "Overlay visibility", ""),
    (
        HotkeyAction::CycleOverlayPreset,
        "Switch overlay layout",
        "",
    ),
    (
        HotkeyAction::ToggleBenchmarkCapture,
        "Start or stop benchmark capture",
        "Starts a capture of the current settings, or the next run of an in-game benchmark.",
    ),
    (HotkeyAction::ApplyFavorite1, "Use favorite 1", ""),
    (HotkeyAction::ApplyFavorite2, "Use favorite 2", ""),
    (HotkeyAction::ApplyFavorite3, "Use favorite 3", ""),
    (
        HotkeyAction::ResetToStock,
        "Emergency reset to Stock",
        "Puts the GPU at Stock and pauses the everyday profile, even in a game. Works in Safe Mode and with Tuning only on.",
    ),
];

/// The accent's name and its 7TV emote (48 px, sharp at 22 px up to 200% scaling).
fn accent_label(accent: AppAccent) -> (&'static str, Arc<Image>) {
    static EMOTES: LazyLock<[Arc<Image>; 3]> = LazyLock::new(|| {
        [
            include_bytes!("../icons/accents/glorp.webp").as_slice(),
            include_bytes!("../icons/accents/blorp.webp"),
            include_bytes!("../icons/accents/plorp.webp"),
        ]
        .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Webp, bytes.to_vec())))
    });
    let (name, index) = match accent {
        AppAccent::Jade => ("Glorp", 0),
        AppAccent::Glacier => ("Blorp", 1),
        AppAccent::Lavender => ("Plorp", 2),
    };
    (name, EMOTES[index].clone())
}

fn taken_key_note(key: &str) -> String {
    format!("Games don’t receive {key} while Millivolt is running.")
}

fn action_label(action: HotkeyAction) -> &'static str {
    HOTKEY_ROWS
        .iter()
        .find(|(a, _, _)| *a == action)
        .map_or("another action", |(_, label, _)| label)
}

/// A recorded shortcut already bound to another action, awaiting the user's choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingConflict {
    pub action: HotkeyAction,
    pub combo: String,
    pub owner: HotkeyAction,
}

/// What a key press means to the shortcut recorder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecorderKey {
    Cancel,
    /// Backspace/Delete without modifiers: remove the shortcut.
    Clear,
    /// Not a usable global shortcut (no modifier, or an unsupported key).
    Invalid,
    /// F12 or Shift+F12, which Windows keeps for debuggers.
    Reserved,
    Combo(String),
}

/// Map a GPUI keystroke to the hotkey syntax `HotkeySpec::parse` accepts: a modifier plus a
/// key, or a lone function key.
pub fn recorder_key(ks: &Keystroke) -> RecorderKey {
    let key = ks.key.as_str();
    if key == "escape" {
        return RecorderKey::Cancel;
    }
    let m = &ks.modifiers;
    let any_modifier = m.control || m.shift || m.alt || m.platform;
    if (key == "backspace" || key == "delete") && !any_modifier {
        return RecorderKey::Clear;
    }
    let (primary, is_fn) = match key {
        k if k.len() >= 2
            && k.starts_with('f')
            && k[1..].parse::<u32>().is_ok_and(|n| (1..=24).contains(&n)) =>
        {
            (k.to_uppercase(), true)
        }
        k if k.len() == 1 && k.chars().all(|ch| ch.is_ascii_alphanumeric()) => {
            (k.to_uppercase(), false)
        }
        "insert" => ("Insert".into(), false),
        "delete" => ("Delete".into(), false),
        "home" => ("Home".into(), false),
        "end" => ("End".into(), false),
        "pageup" => ("PageUp".into(), false),
        "pagedown" => ("PageDown".into(), false),
        "space" => ("Space".into(), false),
        "tab" => ("Tab".into(), false),

        _ => return RecorderKey::Invalid,
    };
    let mut parts: Vec<String> = Vec::new();
    if m.control {
        parts.push("Ctrl".into());
    }
    if m.shift {
        parts.push("Shift".into());
    }
    if m.alt {
        parts.push("Alt".into());
    }
    if m.platform {
        parts.push("Win".into());
    }
    if parts.is_empty() && !is_fn {
        return RecorderKey::Invalid;
    }
    parts.push(primary);
    let combo = parts.join("+");
    if HotkeySpec::parse(&combo).is_ok_and(|spec| spec.reserved_by_windows()) {
        return RecorderKey::Reserved;
    }
    RecorderKey::Combo(combo)
}

pub fn hotkey_for(cfg: &HotkeyConfig, action: HotkeyAction) -> Option<&String> {
    cfg.binding(action)
}

pub fn with_hotkey(
    cfg: &HotkeyConfig,
    action: HotkeyAction,
    combo: Option<String>,
) -> HotkeyConfig {
    let mut next = cfg.clone();
    *next.binding_mut(action) = combo;
    next
}

/// The other action already bound to `combo`, if any (case-insensitive).
pub fn conflict_owner(
    cfg: &HotkeyConfig,
    action: HotkeyAction,
    combo: &str,
) -> Option<HotkeyAction> {
    HOTKEY_ROWS.iter().map(|(a, _, _)| *a).find(|other| {
        *other != action && hotkey_for(cfg, *other).is_some_and(|c| c.eq_ignore_ascii_case(combo))
    })
}

/// Parse the manual-PID field: empty clears it, otherwise a positive 32-bit integer.
pub fn parse_manual_pid(raw: &str) -> Result<Option<u32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<u32>() {
        Ok(pid) if pid > 0 => Ok(Some(pid)),
        _ => Err("Enter a valid positive process ID.".into()),
    }
}

impl MainView {
    fn start_recording(
        &mut self,
        action: HotkeyAction,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_conflict = None;
        self.recorder_hint = None;
        self.recording = Some(action);
        self.core.set_hotkeys_suspended(true);
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn cancel_recording(&mut self) {
        if self.recording.take().is_some() {
            self.recorder_hint = None;
            self.core.set_hotkeys_suspended(false);
        }
    }

    pub fn handle_recorder_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) {
        let Some(action) = self.recording else {
            return;
        };
        match recorder_key(ks) {
            RecorderKey::Cancel => self.cancel_recording(),
            RecorderKey::Clear => {
                self.cancel_recording();
                self.set_hotkey(action, None, cx);
                self.show_notice("Shortcut removed", cx);
                return;
            }
            RecorderKey::Invalid => {
                self.recorder_hint = Some(
                    "Add Ctrl, Alt or Shift so it doesn’t clash with game controls (or use F1–F24).",
                );
            }
            RecorderKey::Reserved => {
                self.recorder_hint = Some("Windows reserves F12 and Shift+F12. Add Ctrl or Alt.");
            }
            RecorderKey::Combo(combo) => {
                self.cancel_recording();
                let hotkeys = self.snapshot.settings.hotkeys.clone();
                if let Some(owner) = conflict_owner(&hotkeys, action, &combo) {
                    // Never save a duplicate; let the user decide whether to move it.
                    self.pending_conflict = Some(PendingConflict {
                        action,
                        combo,
                        owner,
                    });
                } else {
                    self.set_hotkey(action, Some(combo), cx);
                    return;
                }
            }
        }
        cx.notify();
    }

    fn set_hotkey(&mut self, action: HotkeyAction, combo: Option<String>, cx: &mut Context<Self>) {
        self.pending_conflict = None;
        self.edit_settings(cx, move |core| {
            core.update_hotkeys(with_hotkey(
                &core.snapshot().settings.hotkeys,
                action,
                combo,
            ))
        });
    }

    fn reset_hotkey(&mut self, action: HotkeyAction, cx: &mut Context<Self>) {
        let default = hotkey_for(&self.snapshot.default_hotkeys, action).cloned();
        if let Some(combo) = &default
            && let Some(owner) = conflict_owner(&self.snapshot.settings.hotkeys, action, combo)
        {
            self.pending_conflict = Some(PendingConflict {
                action,
                combo: combo.clone(),
                owner,
            });
            cx.notify();
            return;
        }
        self.set_hotkey(action, default, cx);
    }

    fn move_hotkey(&mut self, conflict: PendingConflict, cx: &mut Context<Self>) {
        self.pending_conflict = None;
        self.edit_settings(cx, move |core| {
            let cfg = with_hotkey(&core.snapshot().settings.hotkeys, conflict.owner, None);
            core.update_hotkeys(with_hotkey(&cfg, conflict.action, Some(conflict.combo)))
        });
    }

    pub fn submit_pid(&mut self, cx: &mut Context<Self>) {
        match parse_manual_pid(self.pid_field.read(cx).text()) {
            Ok(pid) => {
                self.pid_error = None;
                self.edit_settings(cx, move |core| core.set_manual_pid(pid));
            }
            Err(err) => {
                self.pid_error = Some(err);
                cx.notify();
            }
        }
    }

    fn auto_apply(&self) -> AutoApplySettings {
        self.snapshot
            .service_state
            .as_ref()
            .map(|s| s.auto_apply)
            .unwrap_or(AutoApplySettings {
                enabled: true,
                logon_delay_s: 20,
                on_resume: true,
            })
    }

    fn send_auto_apply(&mut self, settings: AutoApplySettings, cx: &mut Context<Self>) {
        self.run_action("auto-apply", None, cx, move |core| {
            core.set_auto_apply(settings)
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
    }

    pub fn render_settings(&mut self, cx: &mut Context<Self>) -> Div {
        let tab = self.settings_tab;
        // Without the service, its last state says nothing about now.
        let in_safe_mode = self.snapshot.service_connected
            && matches!(
                self.snapshot.service_state.as_ref().map(|v| &v.safety),
                Some(SafetyState::SafeMode { .. })
            );
        let mut page = div()
            .flex()
            .flex_col()
            .child(page_header("Settings"))
            .child(crate::widgets::tab_strip(
                "settings-tab",
                &SettingsTab::ALL,
                tab,
                cx.listener(|this, t: &SettingsTab, _, cx| {
                    this.cancel_recording();
                    this.settings_tab = *t;
                    this.scroll_tab_to_top(crate::view::NavTab::Settings);
                    cx.notify();
                }),
            ));
        if in_safe_mode && tab != SettingsTab::Safety {
            page = page.child(
                grouped(vec![
                    row(
                        "Safe Mode is on",
                        Some("Automatic tuning is blocked.".into()),
                        button_sm(
                            "review-safe",
                            "Review",
                            Btn::Secondary,
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.cancel_recording();
                                this.settings_tab = SettingsTab::Safety;
                                cx.notify();
                            }),
                        ),
                    )
                    .into_any_element(),
                ])
                .mt(px(12.)),
            );
        }
        match tab {
            SettingsTab::General => {
                let appearance = self.render_appearance(cx);
                let backup = self.render_backup(cx);
                let windows = self.render_autostart(cx);
                let help = self.render_help(cx);
                page.child(crate::alpine::paired(
                    !self.narrow,
                    crate::alpine::section(
                        section_label("Appearance"),
                        appearance,
                        "settings-appearance",
                    ),
                    crate::alpine::section(
                        section_label("Backup and restore"),
                        backup,
                        "settings-backup",
                    ),
                ))
                .child(crate::alpine::paired(
                    !self.narrow,
                    crate::alpine::section(section_label("Windows"), windows, "settings-windows"),
                    crate::alpine::section(section_label("Help"), help, "settings-help"),
                ))
            }
            SettingsTab::Safety => {
                page = page
                    .children(
                        self.render_driver_notice(cx)
                            .map(|n| div().mt(px(12.)).child(n)),
                    )
                    .child(section_label("GPU settings"))
                    .children(self.render_safety_summary());
                if let Some(panel) = self.render_safe_mode_panel(cx) {
                    return page.child(section_label("Safe Mode")).child(panel);
                }
                page.child(section_label("Everyday profile"))
                    .child(self.render_startup(cx))
                    .child(section_label("Protection"))
                    .child(self.render_safety(cx))
            }
            SettingsTab::GamesSensors => page
                .child(section_label("Games"))
                .child(self.render_games(cx))
                .child(section_label("Sensors"))
                .child(self.render_sensors(cx))
                .child(
                    div()
                        .mt(px(18.))
                        .mx(px(1.))
                        .text_size(px(11.5))
                        .text_color(c(faint()))
                        .child(
                            "Millivolt is designed to avoid known anti-cheat triggers: no \
                             injection, no hooks, no vulnerable drivers. Check each game's rules.",
                        ),
                ),
            SettingsTab::Controls => page
                .child(section_label("Keyboard shortcuts"))
                .child(self.render_shortcuts(cx))
                .child(section_label("Stream Deck"))
                .child(self.render_stream_deck(cx)),
        }
    }

    fn render_help(&self, cx: &mut Context<Self>) -> Div {
        grouped(vec![
            row(
                "Logs",
                Some("What the app and its service did. They stay on this PC.".into()),
                button_sm(
                    "open-logs",
                    "Open logs folder",
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        // The app and the service each have their own.
                        for folder in this.core.log_folders() {
                            cx.open_with_system(&folder);
                        }
                    }),
                ),
            )
            .into_any_element(),
            row(
                "Something not working?",
                Some("Opens a form on GitHub. Millivolt sends nothing itself.".into()),
                button_sm(
                    "report-bug",
                    "Report a bug",
                    Btn::Secondary,
                    true,
                    |_, _, cx| cx.open_url(BUG_REPORT_URL),
                ),
            )
            .into_any_element(),
        ])
    }

    fn render_autostart(&mut self, cx: &mut Context<Self>) -> Div {
        let autostart = self.snapshot.autostart_enabled;
        grouped(vec![
            row(
                "Register Millivolt at sign-in",
                Some(
                    "Windows can still block the tray app. Everyday tuning is under Safety.".into(),
                ),
                switch(
                    "autostart",
                    autostart,
                    true,
                    cx.listener(move |this, _, _, cx| {
                        this.edit_settings(cx, move |core| core.set_windows_autostart(!autostart));
                    }),
                ),
            )
            .into_any_element(),
            row(
                "Startup apps",
                Some("Check whether Windows allows Millivolt to start.".into()),
                button_sm(
                    "windows-startup",
                    "Open settings",
                    Btn::Secondary,
                    true,
                    |_, _, cx| cx.open_url("ms-settings:startupapps"),
                ),
            )
            .into_any_element(),
        ])
    }

    fn mode_toggle(&self, cx: &mut Context<Self>) -> Div {
        let view = cx.weak_entity();
        segmented(
            "settings-mode",
            &[
                (AppTheme::Dark, "Dark".into()),
                (AppTheme::Light, "Light".into()),
            ],
            self.snapshot.settings.theme,
            true,
            move |theme, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.edit_settings(cx, move |core| core.set_theme(theme))
                });
            },
        )
    }

    fn render_appearance(&self, cx: &mut Context<Self>) -> Div {
        let current = &self.snapshot.settings;
        let mut choices = div().flex().flex_wrap().gap(px(4.));
        for accent in AppAccent::ALL {
            let (name, emote) = accent_label(accent);
            let color = c(crate::theme::accent_color(current.theme, accent));
            choices = choices.child(
                div()
                    .id(name)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .h(px(30.))
                    .text_size(px(12.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(white(0.))
                    .when(current.accent == accent, |d| {
                        d.border_color(color).bg(white(0.06))
                    })
                    .tab_index(0)
                    .focus_visible(crate::widgets::focus_ring)
                    .cursor_pointer()
                    .hover(|d| d.bg(white(0.09)))
                    .child(img(emote).flex_none().size(px(22.)))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_settings(cx, move |core| core.set_accent(accent))
                    })),
            );
        }
        grouped(vec![
            row(
                "Mode",
                Some("The in-game overlay is always dark.".into()),
                self.mode_toggle(cx),
            )
            .into_any_element(),
            row(
                "Accent",
                Some("Colors selections, switches and charts.".into()),
                choices,
            )
            .into_any_element(),
        ])
    }

    fn render_startup(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let Some(svc) = s.service_state.as_ref().filter(|_| s.service_connected) else {
            return grouped(vec![
                row(
                    "Apply my everyday profile at sign-in",
                    Some(
                        "Connect to the Millivolt service to view or change sign-in settings."
                            .into(),
                    ),
                    badge("Unavailable", faint()),
                )
                .into_any_element(),
            ]);
        };
        let auto = svc.auto_apply;
        let can_edit = s.service_connected && self.busy.is_none();
        let delay = self.logon_delay_draft.unwrap_or(auto.logon_delay_s);
        let daily = svc
            .daily_profile
            .as_ref()
            .map(|p| resolve_profile_title(Some(&p.id), s));
        let daily_paused = svc.daily_paused;
        let auto_sub = match daily {
            Some(title) if daily_paused => {
                format!("Everyday profile: {title} (paused while Undervolt is off)")
            }
            Some(title) => format!("Everyday profile: {title}"),
            None => "Choose “Use every day” on the Tuning page first.".into(),
        };

        let delay_slider = self.slider(
            SliderKey::LogonDelay,
            delay as f32,
            Range::new(0.0, 120.0, 5.0).enabled(can_edit && auto.enabled),
            |this, v, cx| {
                this.logon_delay_draft = Some(v as u32);
                cx.notify();
            },
            Some(|this, cx| {
                if let Some(v) = this.logon_delay_draft.take() {
                    let auto = this.auto_apply();
                    if v != auto.logon_delay_s {
                        this.send_auto_apply(
                            AutoApplySettings {
                                logon_delay_s: v,
                                ..auto
                            },
                            cx,
                        );
                    } else {
                        cx.notify();
                    }
                }
            }),
            cx,
        );

        grouped(vec![
            row(
                "Apply my everyday profile at sign-in",
                Some(auto_sub.into()),
                switch(
                    "auto-apply",
                    auto.enabled,
                    can_edit,
                    cx.listener(move |this, _, _, cx| {
                        this.send_auto_apply(
                            AutoApplySettings {
                                enabled: !auto.enabled,
                                ..auto
                            },
                            cx,
                        )
                    }),
                ),
            )
            .into_any_element(),
            row(
                "Wait before applying",
                Some(
                    "Time to skip it from the tray if something feels wrong. Holding Shift while \
                     signing in skips it too."
                        .into(),
                ),
                with_value(delay_slider, format!("{delay} s")),
            )
            .into_any_element(),
            row(
                "Apply again after sleep",
                None,
                switch(
                    "on-resume",
                    auto.on_resume,
                    can_edit && auto.enabled,
                    cx.listener(move |this, _, _, cx| {
                        this.send_auto_apply(
                            AutoApplySettings {
                                on_resume: !auto.on_resume,
                                ..auto
                            },
                            cx,
                        )
                    }),
                ),
            )
            .into_any_element(),
        ])
    }

    fn render_shortcuts(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let mut rows: Vec<AnyElement> = Vec::new();
        for (idx, (action, label, desc)) in HOTKEY_ROWS.iter().copied().enumerate() {
            let current = hotkey_for(&s.settings.hotkeys, action).cloned();
            let default = hotkey_for(&s.default_hotkeys, action).cloned();
            let is_recording = self.recording == Some(action);
            let is_default = current.as_deref().unwrap_or("").to_lowercase()
                == default.as_deref().unwrap_or("").to_lowercase();
            let conflict = self.pending_conflict.clone().filter(|p| p.action == action);
            let status_conflict = s
                .hotkey_statuses
                .iter()
                .find(|st| st.action == action)
                .and_then(|st| st.conflict.clone());

            let subtitle: Option<SharedString> = if is_recording {
                Some(
                    self.recorder_hint
                        .unwrap_or("Press the new shortcut. Esc cancels, Backspace removes it.")
                        .into(),
                )
            } else if let Some(msg) = status_conflict.clone() {
                Some(msg.into())
            } else if let Some(slot) = action.favorite_slot() {
                Some(match s.settings.favorite_profiles[slot].as_ref() {
                    Some(id) => resolve_profile_title(Some(id), s).into(),
                    None => "No profile starred".into(),
                })
            } else if desc.is_empty() {
                None
            } else {
                Some(desc.into())
            };
            // `RegisterHotKey` keeps the key from every other app, so say so while it is set.
            let taken = current.as_deref().filter(|combo| {
                !is_recording
                    && status_conflict.is_none()
                    && HotkeySpec::parse(combo).is_ok_and(|spec| spec.takes_key_from_games())
            });
            let subtitle = match (subtitle, taken) {
                (Some(text), Some(key)) => {
                    let gap = if text.ends_with('.') { " " } else { " \u{b7} " };
                    Some(format!("{text}{gap}{}", taken_key_note(key)).into())
                }
                (None, Some(key)) => Some(taken_key_note(key).into()),
                (subtitle, None) => subtitle,
            };

            let has_subtitle = subtitle.is_some();

            let keys: AnyElement = if is_recording {
                div()
                    .px(px(4.))
                    .text_size(px(12.))
                    .text_color(c(cyan()))
                    .child("Press keys…")
                    .into_any_element()
            } else {
                match &current {
                    Some(combo) => keycaps(combo).into_any_element(),
                    None => div()
                        .px(px(9.))
                        .h(px(24.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(line())
                        .text_size(px(12.))
                        .text_color(c(muted()))
                        .child(centered_label("Not set", 12., 22.))
                        .into_any_element(),
                }
            };
            let recorder = div()
                .id(("record", idx))
                .px(px(6.))
                .py(px(4.))
                .rounded(px(8.))
                .cursor_pointer()
                .when(is_recording, |d| {
                    d.border_1().border_color(c(cyan())).bg(ca(cyan(), 0.08))
                })
                .when(!is_recording, |d| d.hover(|st| st.bg(white(0.05))))
                .child(keys)
                .tab_index(0)
                .focus_visible(crate::widgets::focus_ring)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.recording == Some(action) {
                        this.cancel_recording();
                        cx.notify();
                    } else {
                        this.cancel_recording();
                        this.start_recording(action, window, cx);
                    }
                }));

            let control =
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(recorder)
                    // The slot stays when there is nothing to reset, so the shortcuts line up.
                    .child(div().flex_none().size(px(26.)).when(
                        !is_default && !is_recording,
                        |d| {
                            d.child(icon_button(
                                ("reset-hk", idx),
                                icons::RESET,
                                true,
                                cx.listener(move |this, _, _, cx| this.reset_hotkey(action, cx)),
                            ))
                        },
                    ));

            let mut item = div().flex().flex_col().child(
                row(label, subtitle, control)
                    .when(action == HotkeyAction::ToggleOverlay, |r| {
                        r.min_h(px(42.)).pb(px(if has_subtitle { 7. } else { 0. }))
                    })
                    .when(status_conflict.is_some() && !is_recording, |r| {
                        r.text_color(c(CORAL_SOFT))
                    }),
            );
            if action == HotkeyAction::ToggleOverlay {
                use OverlayVisibilityMode::{AlwaysOn, InGamesOnly, Off};
                let shortcut = s.settings.overlay_shortcut;
                let entity = cx.entity();
                let mut options = div()
                    .mx(px(14.))
                    .mb(px(12.))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.))
                    .child(segmented(
                        "overlay-shortcut",
                        &[
                            (false, "Restore last mode".into()),
                            (true, "Cycle modes".into()),
                        ],
                        shortcut != OverlayShortcut::RestoreLast,
                        true,
                        move |cycle, _, cx| {
                            entity.update(cx, |this, cx| {
                                if cycle == (shortcut == OverlayShortcut::RestoreLast) {
                                    let next = if cycle {
                                        OverlayShortcut::Cycle { skip: None }
                                    } else {
                                        OverlayShortcut::RestoreLast
                                    };
                                    this.edit_settings(cx, move |core| {
                                        core.set_overlay_shortcut(next)
                                    });
                                }
                            });
                        },
                    ));
                if let OverlayShortcut::Cycle { skip } = shortcut {
                    let mut modes = div().flex().flex_wrap().items_center().gap(px(6.));
                    for (id, mode, name) in [
                        ("hk-off", Off, "Off"),
                        ("hk-games", InGamesOnly, "In games"),
                        ("hk-always", AlwaysOn, "Always on"),
                    ] {
                        let checked = skip != Some(mode);
                        let locked = skip.is_some() && checked;
                        modes = modes.child(
                            chip(
                                id,
                                name,
                                checked,
                                cx.listener(move |this, _, _, cx| {
                                    if !locked {
                                        this.edit_settings(cx, move |core| {
                                            core.set_overlay_shortcut(OverlayShortcut::Cycle {
                                                skip: checked.then_some(mode),
                                            })
                                        });
                                    }
                                }),
                            )
                            .when(locked, |d| d.cursor_default().opacity(0.7)),
                        );
                    }
                    options = options.child(modes).child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(muted()))
                            .child("Choose at least two modes."),
                    );
                }
                item = item.child(options);
            }
            if let Some(conflict) = conflict {
                let moved = conflict.clone();
                item = item.child(
                    div()
                        .mx(px(14.))
                        .mb(px(10.))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(ca(AMBER, 0.3))
                        .bg(ca(AMBER, 0.07))
                        .px(px(12.))
                        .py(px(8.))
                        .text_size(px(12.))
                        .child(div().flex_1().text_color(c(AMBER_TEXT)).child(format!(
                            "{} is already used for “{}”.",
                            conflict.combo.replace('+', " + "),
                            action_label(conflict.owner)
                        )))
                        .child(button_sm(
                            ("hk-move", idx),
                            "Use it here instead",
                            Btn::Warning,
                            true,
                            cx.listener(move |this, _, _, cx| this.move_hotkey(moved.clone(), cx)),
                        ))
                        .child(button_sm(
                            ("hk-keep", idx),
                            "Keep it there",
                            Btn::Secondary,
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.pending_conflict = None;
                                cx.notify();
                            }),
                        )),
                );
            }
            rows.push(item.into_any_element());
        }
        grouped(rows)
    }

    fn render_sensors(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let selected = s.settings.cpu_sensor_backend;
        let in_use = match s.telemetry.as_ref().map(|t| t.cpu.source) {
            Some(CpuSensorTier::PawnIo) => ("Detailed, using the PawnIO driver", mint()),
            Some(CpuSensorTier::Mock) => ("Demo data", AMBER),
            Some(_) => ("Basic, from Windows", SLATE),
            None => ("Waiting for the first reading", SLATE),
        };
        let (pm_text, pm_dot, pm_sub) = match &s.presentmon_status {
            _ if s.settings.tuning_only => ("Paused", SLATE, Some("Tuning only is on.")),
            PresentMonStatus::Connected { .. } => ("Connected", mint(), None),
            PresentMonStatus::Reconnecting { .. } => ("Reconnecting…", AMBER, None),
            PresentMonStatus::Unavailable { .. } => (
                "Not running",
                CORAL,
                Some("Install Intel PresentMon to see FPS and frame times."),
            ),
        };
        let entity = cx.entity();
        let options: Vec<(CpuSensorBackendPreference, SharedString)> = vec![
            (CpuSensorBackendPreference::AutoPawnIo, "Detailed".into()),
            (CpuSensorBackendPreference::PdhOnly, "Basic".into()),
        ];
        grouped(vec![
            row(
                "CPU readings",
                Some(
                    if selected == CpuSensorBackendPreference::AutoPawnIo {
                        "Temperature and power need the signed PawnIO driver. Without it, Millivolt \
                         falls back to Basic."
                    } else {
                        "Usage and clock from Windows. Temperature and power show as n/a."
                    }
                    .into(),
                ),
                segmented("cpu-backend", &options, selected, true, move |backend, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.edit_settings(cx,move |core| core.set_cpu_sensor_backend(backend));
                    });
                }),
            )
            .into_any_element(),
            row(
                "Currently using",
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(12.5))
                    .text_color(c(muted()))
                    .child(div().size(px(7.)).rounded_full().bg(c(in_use.1)))
                    .child(in_use.0),
            )
            .into_any_element(),
            row(
                "PresentMon",
                pm_sub.map(Into::into),
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(12.5))
                    .text_color(c(muted()))
                    .child(div().size(px(7.)).rounded_full().bg(c(pm_dot)))
                    .child(pm_text),
            )
            .into_any_element(),
        ])
    }

    fn render_games(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let enabled = s.settings.tuning_only;
        let explanation = if s.bench.running {
            "Finish the current test to change this setting."
        } else {
            "Stop game detection, frame monitoring, in-game capture and the overlay. GPU tuning and hardware readings stay available."
        };
        let toggle = switch(
            "tuning-only",
            enabled,
            !s.bench.running,
            cx.listener(move |this, _, _, cx| {
                this.edit_settings(cx, move |core| core.set_tuning_only(!enabled));
            }),
        );
        let tuning = row("Tuning only", Some(explanation.into()), toggle).into_any_element();
        // Tuning only can't unload a kernel driver other apps may share, so say it stays.
        let pawnio = self.pawnio_driver_installed().then(|| {
            row(
                "PawnIO driver",
                Some(
                    "Stays installed when Tuning only is on. If a game blocks it, remove it \
                     under Updates."
                        .into(),
                ),
                button_sm(
                    "tuning-only-pawnio",
                    "Open Updates",
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| this.switch_tab(NavTab::Components, cx)),
                ),
            )
            .into_any_element()
        });
        if enabled {
            return grouped(std::iter::once(tuning).chain(pawnio).collect());
        }
        let has_manual = s.settings.manual_pid.is_some();
        let mut ignored = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(px(6.))
            .max_w(px(320.));
        if s.settings.ignored_game_exes.is_empty() {
            ignored = ignored.child(
                div()
                    .text_size(px(12.5))
                    .text_color(c(muted()))
                    .child("None"),
            );
        }
        for (idx, exe) in s.settings.ignored_game_exes.iter().enumerate() {
            let target = exe.clone();
            ignored = ignored.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .h(px(24.))
                    .pl(px(9.))
                    .pr(px(2.))
                    .rounded_full()
                    .border_1()
                    .border_color(line_strong())
                    .text_size(px(12.))
                    .text_color(c(text_soft()))
                    .child(crate::widgets::centered_text(exe.clone(), 12., 22.))
                    .child(
                        div()
                            .id(("unignore", idx))
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .text_color(c(muted()))
                            .cursor_pointer()
                            .group(ICO_HOST)
                            .hover(|st| st.bg(white(0.08)).text_color(c(text())))
                            .child(ico_hover(icons::X, 11., muted(), c(text())))
                            .tab_index(0)
                            .focus_visible(crate::widgets::focus_ring)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let target = target.clone();
                                this.edit_settings(cx, move |core| core.unignore_game_exe(&target));
                            })),
                    ),
            );
        }

        let pid_control = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().w(px(120.)).child(self.pid_field.clone()))
            .child(button_sm(
                "pid-apply",
                "Track",
                Btn::Secondary,
                true,
                cx.listener(|this, _, _, cx| this.submit_pid(cx)),
            ))
            .when(has_manual, |d| {
                d.child(icon_button(
                    "pid-clear",
                    icons::X,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.pid_field.update(cx, |f, cx| f.set_text("", cx));
                        this.pid_error = None;
                        this.edit_settings(cx, move |core| core.set_manual_pid(None));
                    }),
                ))
            });

        let mut rows = vec![tuning];
        rows.extend(pawnio);
        rows.extend([
            row(
                "Track a specific game",
                Some(
                    self.pid_error
                        .clone()
                        .map(|e| format!("⚠ {e}"))
                        .unwrap_or_else(|| {
                            "Only if a game isn’t picked up: enter its process ID from Task \
                             Manager › Details."
                                .into()
                        })
                        .into(),
                ),
                pid_control,
            )
            .into_any_element(),
            row(
                "Apps that aren’t games",
                Some("Mark one from the Overlay page while it’s running.".into()),
                ignored,
            )
            .into_any_element(),
        ]);
        grouped(rows)
    }

    fn render_stream_deck(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let entity = cx.entity();
        let options: Vec<(ApplyMode, SharedString)> = vec![
            (ApplyMode::Session, "Until reboot".into()),
            (ApplyMode::Daily, "Every day".into()),
        ];
        let mut rows = vec![
            row(
                "When a key applies a profile",
                Some("“Every day” also makes it your everyday profile.".into()),
                segmented(
                    "ws-mode",
                    &options,
                    s.settings.ws_apply_mode,
                    true,
                    move |mode, _, cx| {
                        entity.update(cx, |this, cx| {
                            this.edit_settings(cx, move |core| core.set_ws_apply_mode(mode));
                        });
                    },
                ),
            )
            .into_any_element(),
        ];
        rows.extend(self.stream_deck_rows(true, cx));
        grouped(rows)
    }

    fn render_safety(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let svc = s.service_state.as_ref().filter(|_| s.service_connected);
        let can_act = s.service_connected && self.busy.is_none();
        let crashes = svc.map(|v| v.unclean_stops_24h + v.driver_resets_24h);
        grouped(vec![
            row(
                "Crash protection",
                Some(
                    "If your everyday profile causes 2 crashes within a day, Millivolt goes back to \
                     Stock and turns on Safe Mode. Protection is always on."
                        .into(),
                ),
                match crashes {
                    None => badge("Unavailable", faint()),
                    Some(0) => badge("No crashes", mint()),
                    Some(n) => badge(
                        format!("{n} in the last day"),
                        if n >= 2 { CORAL } else { AMBER },
                    ),
                },
            )
            .into_any_element(),
            row(
                "Safe Mode",
                Some(
                    "Go back to Stock now and block tuning until you leave Safe Mode. Saved \
                     profiles don't change. Tests never count as crashes."
                        .into(),
                ),
                button_sm(
                    "enter-safe",
                    "Enter Safe Mode",
                    Btn::Danger,
                    can_act,
                    cx.listener(|this, _, _, cx| {
                        this.run_action(
                            "enter-safe",
                            Some("Safe Mode is on. Your GPU is at Stock"),
                            cx,
                            |core| core.enter_safe_mode().map(|_| ()).map_err(|e| e.to_string()),
                        );
                    }),
                ),
            )
            .into_any_element(),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Modifiers;

    fn ks(key: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.into(),
            key_char: None,
        }
    }

    #[test]
    fn recorder_builds_canonical_combos() {
        let ctrl_shift = Modifiers {
            control: true,
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            recorder_key(&ks("o", ctrl_shift)),
            RecorderKey::Combo("Ctrl+Shift+O".into())
        );
        assert_eq!(
            recorder_key(&ks("f10", Modifiers::default())),
            RecorderKey::Combo("F10".into())
        );
        // Windows refuses F12 alone and with Shift, but not with Ctrl.
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        for modifiers in [Modifiers::default(), shift] {
            assert_eq!(recorder_key(&ks("f12", modifiers)), RecorderKey::Reserved);
        }
        assert_eq!(
            recorder_key(&ks("f12", ctrl_shift)),
            RecorderKey::Combo("Ctrl+Shift+F12".into())
        );
        assert_eq!(
            recorder_key(&ks("f13", Modifiers::default())),
            RecorderKey::Combo("F13".into())
        );
        assert_eq!(
            recorder_key(&ks(
                "pageup",
                Modifiers {
                    alt: true,
                    ..Default::default()
                }
            )),
            RecorderKey::Combo("Alt+PageUp".into())
        );
        assert_eq!(
            recorder_key(&ks("o", Modifiers::default())),
            RecorderKey::Invalid
        );
        assert_eq!(
            recorder_key(&ks("!", Modifiers::default())),
            RecorderKey::Invalid
        );
        assert_eq!(recorder_key(&ks("escape", ctrl_shift)), RecorderKey::Cancel);
        // Backspace/Delete alone unbind; with a modifier, Delete is a normal combo key.
        assert_eq!(
            recorder_key(&ks("backspace", Modifiers::default())),
            RecorderKey::Clear
        );
        assert_eq!(
            recorder_key(&ks("delete", Modifiers::default())),
            RecorderKey::Clear
        );
        assert_eq!(
            recorder_key(&ks("delete", ctrl_shift)),
            RecorderKey::Combo("Ctrl+Shift+Delete".into())
        );
    }

    #[test]
    fn recorded_combos_are_accepted_by_the_hotkey_parser() {
        let mods = Modifiers {
            control: true,
            alt: true,
            platform: true,
            ..Default::default()
        };
        for key in ["a", "7", "f24", "insert", "space", "tab", "end"] {
            let RecorderKey::Combo(combo) = recorder_key(&ks(key, mods)) else {
                panic!("{key} should record");
            };
            millivolt_shared::HotkeySpec::parse(&combo)
                .expect("parser must accept recorder output");
        }
    }

    #[test]
    fn conflicts_are_detected_case_insensitively() {
        let cfg = HotkeyConfig {
            toggle_overlay: Some("Ctrl+Shift+O".into()),
            cycle_overlay_preset: Some("Ctrl+Shift+P".into()),
            ..Default::default()
        };
        assert_eq!(
            conflict_owner(&cfg, HotkeyAction::CycleOverlayPreset, "ctrl+shift+o"),
            Some(HotkeyAction::ToggleOverlay)
        );
        assert_eq!(
            conflict_owner(&cfg, HotkeyAction::ToggleOverlay, "Ctrl+Shift+O"),
            None
        );
        let moved = with_hotkey(
            &cfg,
            HotkeyAction::ToggleBenchmarkCapture,
            Some("F9".into()),
        );
        assert_eq!(moved.toggle_benchmark_capture.as_deref(), Some("F9"));
    }

    #[test]
    fn manual_pid_parsing() {
        assert_eq!(parse_manual_pid("  "), Ok(None));
        assert_eq!(parse_manual_pid("4242"), Ok(Some(4242)));
        assert!(parse_manual_pid("0").is_err());
        assert!(parse_manual_pid("99999999999").is_err());
    }
}
