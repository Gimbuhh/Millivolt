//! Tuning page: what is applied now, a goal picker, a four-step "how far" control over the
//! vetted preset risk tiers, Try/Every-day apply buttons, and an Advanced section for the card
//! family, the stock reference curve and custom profiles.

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, IntoElement, MouseButton, SharedString,
    Subscription, deferred, div, prelude::*, px, relative,
};
use millivolt_desktop_core::core::{DesktopStateSnapshot, VettedPresetDto};
use millivolt_shared::{
    ActiveTuningState, ApplyMode, CurveSpec, GpuSelector, MemorySpec, PresetGoal, PresetId,
    PresetRiskTier, ProfileId, SafeModeReason, SafetyState, StorageHealth, TuningProfile,
};

use crate::text_field::{Submit, TextField};
use crate::theme::{
    AMBER, AMBER_TEXT, CORAL, CORAL_SOFT, CYAN, FAINT, MINT, MUTED, SLATE, TEXT_SOFT, TEXT_STRONG,
    c, ca, line, line_strong, white,
};
use crate::view::MainView;
use crate::widgets::{
    Btn, badge, banner, banner_text, button, button_sm, card_bg, disclosure, error_line, grouped,
    ico, icon_button, icons, menu_item, menu_panel, page_header, row, section_label, segmented,
    select_trigger, star_button,
};

/// VRAM offset unit in the custom-profile form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemMode {
    Stock,
    OffsetMhz,
    OffsetPct,
}

/// Open "New profile" / "Edit profile" form. Fields are entities so they keep caret/focus state.
pub struct CustomForm {
    /// The custom profile being edited (its ID stays); `None` = a new profile.
    pub editing: Option<ProfileId>,
    pub name: Entity<TextField>,
    pub mv: Entity<TextField>,
    pub mhz: Entity<TextField>,
    pub mem_val: Entity<TextField>,
    pub mem_mode: MemMode,
    pub error: Option<String>,
    _submit: Vec<Subscription>,
}

pub(crate) const GOALS: [PresetGoal; 3] = [
    PresetGoal::PowerCutSamePerf,
    PresetGoal::DeepPowerCut,
    PresetGoal::PerfBoost,
];
pub(crate) const STRENGTHS: [PresetRiskTier; 4] = [
    PresetRiskTier::Low,
    PresetRiskTier::Moderate,
    PresetRiskTier::High,
    PresetRiskTier::VeryHigh,
];

impl MainView {
    /// Opens the form for a new profile (`None`) or prefilled with an existing custom profile.
    pub(crate) fn open_custom_form(
        &mut self,
        existing: Option<&TuningProfile>,
        cx: &mut Context<Self>,
    ) {
        let f = existing.map_or_else(CustomFields::example, CustomFields::from_profile);
        let name = cx.new(|cx| TextField::new(cx, &f.name, "").max_chars(48));
        let mv = cx.new(|cx| TextField::new(cx, &f.mv, "").digits(4).suffix("mV"));
        let mhz = cx.new(|cx| {
            TextField::new(cx, &f.mhz, "Automatic")
                .digits(4)
                .suffix("MHz")
        });
        let mem_unit = mem_unit(f.mem_mode);
        let mem_val = cx.new(|cx| {
            TextField::new(cx, &f.mem_val, "")
                .signed_number()
                .suffix(mem_unit)
        });
        let submit = [&name, &mv, &mhz, &mem_val]
            .into_iter()
            .map(|f| cx.subscribe(f, |this, _, _: &Submit, cx| this.submit_custom_form(cx)))
            .collect();
        self.custom_form = Some(CustomForm {
            editing: existing.map(|p| p.id.clone()),
            name,
            mv,
            mhz,
            mem_val,
            mem_mode: f.mem_mode,
            error: None,
            _submit: submit,
        });
        cx.notify();
    }

    fn submit_custom_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.custom_form.as_mut() else {
            return;
        };
        let editing = form.editing.clone();
        // A new profile gets an ID made from its name; an edited one keeps its ID, which links
        // favorites, results and the everyday profile.
        let id_text = editing.as_ref().map_or_else(
            || {
                let taken = taken_profile_ids(&self.snapshot);
                profile_id_from_name(form.name.read(cx).text(), |id| taken.contains(id))
            },
            |id| id.as_str().to_string(),
        );
        let built = build_custom_profile(
            &id_text,
            form.name.read(cx).text(),
            form.mv.read(cx).text(),
            form.mhz.read(cx).text(),
            form.mem_mode,
            form.mem_val.read(cx).text(),
        );
        let profile = match built {
            Ok(p) => p,
            Err(err) => {
                form.error = Some(err);
                cx.notify();
                return;
            }
        };
        // Editing a profile that is in use (or the everyday one) applies the new settings the
        // same way, so the card and the service's copy never keep the old ones (H8: the save
        // button says so, an explicit apply).
        let reapply = editing
            .as_ref()
            .and_then(|id| edit_apply_mode(&self.snapshot, id));
        match self.core.save_custom_profile(profile.clone()) {
            Ok(_) => {
                self.custom_form = None;
                self.refresh(cx);
                match reapply {
                    Some(mode) => self.apply(profile, mode, cx),
                    None => self.show_notice("Profile saved", cx),
                }
            }
            Err(err) => {
                if let Some(form) = self.custom_form.as_mut() {
                    form.error = Some(err);
                }
                cx.notify();
            }
        }
    }

    fn apply(&mut self, profile: TuningProfile, mode: ApplyMode, cx: &mut Context<Self>) {
        let ok = match mode {
            ApplyMode::Session => "Applied until you reboot",
            ApplyMode::Daily => "Applied, and will be used every day",
        };
        self.run_action("apply", Some(ok), cx, move |core| {
            core.apply_profile(profile, mode)
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
    }

    pub(crate) fn active_family(&self) -> String {
        let s = &self.snapshot;
        let families = preset_families(&s.vetted_presets);
        let detected = s
            .telemetry
            .as_ref()
            .map(|t| t.gpu.name.clone())
            .or_else(|| s.tuner_status.as_ref().and_then(|t| t.gpu_name.clone()));
        self.selected_family
            .clone()
            .filter(|f| families.contains(f))
            .unwrap_or_else(|| guess_family_for_gpu(detected.as_deref(), &families))
    }

    pub fn render_tuning(&mut self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .child(page_header("Tuning"))
            .children(self.render_tuning_banners(cx))
            .child(self.render_status_card(cx))
            .children(self.render_track_record(cx))
            .child(section_label("What do you want?"))
            .child(self.render_goals(cx))
            .child(section_label("How far to push it"))
            .child(self.render_strength(cx))
            .child(self.render_apply_row(cx))
            .child(disclosure(
                "tuning-advanced",
                "Advanced",
                self.tuning_advanced,
                cx.listener(|this, _, _, cx| {
                    this.tuning_advanced = !this.tuning_advanced;
                    this.family_menu_open = false;
                    cx.notify();
                }),
            ))
            .when(self.tuning_advanced, |d| {
                d.child(self.render_tuning_advanced(cx))
            })
    }

    fn render_tuning_banners(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let s = &self.snapshot;
        let svc = s.service_state.as_ref();
        let mut out = Vec::new();
        if !s.service_connected {
            out.push(
                banner(CORAL)
                    .mt(px(16.))
                    .child(ico(icons::WARNING, 16.).text_color(c(CORAL)))
                    .child({
                        let (_, title, body) = crate::widgets::service_unavailable_text(s);
                        banner_text(title, body, CORAL_SOFT)
                    })
                    .child(button_sm(
                        "svc-retry",
                        "Try again",
                        Btn::Secondary,
                        self.busy.is_none(),
                        cx.listener(|this, _, _, cx| {
                            this.run_action("refresh", None, cx, |core| {
                                core.refresh_service_state(true);
                                Ok(())
                            });
                        }),
                    ))
                    .into_any_element(),
            );
        }
        if let Some(StorageHealth::Insecure { reason }) = svc.map(|v| &v.storage) {
            out.push(
                banner(CORAL)
                    .mt(px(16.))
                    .child(ico(icons::SHIELD, 16.).text_color(c(CORAL)))
                    .child(banner_text(
                        "Millivolt’s protected folder has unsafe permissions",
                        format!("Nothing will be run from it until this is repaired. {reason}"),
                        CORAL_SOFT,
                    ))
                    .into_any_element(),
            );
        }
        if let Some(SafetyState::AutoApplyPending { seconds_left }) = svc.map(|v| &v.safety) {
            let daily = svc
                .and_then(|v| v.daily_profile.as_ref())
                .map(|p| resolve_profile_title(Some(&p.id), s))
                .unwrap_or_else(|| "your everyday profile".into());
            out.push(
                banner(AMBER)
                    .mt(px(16.))
                    .child(ico(icons::CLOCK, 16.).text_color(c(AMBER)))
                    .child(banner_text(
                        format!("Applying your everyday profile in {seconds_left} s"),
                        daily,
                        AMBER_TEXT,
                    ))
                    .child(button_sm(
                        "skip-auto",
                        "Skip this time",
                        Btn::Warning,
                        self.busy.is_none(),
                        cx.listener(|this, _, _, cx| {
                            this.run_action("skip", Some("Skipped for this sign-in"), cx, |core| {
                                core.skip_next_auto_apply()
                                    .map(|_| ())
                                    .map_err(|e| e.to_string())
                            });
                        }),
                    ))
                    .into_any_element(),
            );
        }
        out.extend(self.render_failed_everyday_banner(cx));
        // A Strong or Max everyday profile that hasn't passed a stress test yet (§8.B).
        if let Some(daily) = self.stress_offer() {
            let id = daily.id.clone();
            let dismiss_id = daily.id.clone();
            out.push(
                banner(CYAN)
                    .mt(px(16.))
                    .child(ico(icons::PULSE, 16.).text_color(c(CYAN)))
                    .child(banner_text(
                        format!("Check {} with a stress test", daily.name),
                        "Strong undervolts can crash in some games. A 30-minute stress test \
                         runs it under heavy, changing and light loads and stops at the first \
                         sign of trouble.",
                        TEXT_STRONG,
                    ))
                    .child(button_sm(
                        "stress-offer",
                        "Set up test",
                        Btn::Primary,
                        true,
                        cx.listener(move |this, _, _, cx| this.open_stress_for(id.clone(), cx)),
                    ))
                    .child(button_sm(
                        "stress-offer-later",
                        "Not now",
                        Btn::Secondary,
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.stress.offer_dismissed_for = Some(dismiss_id.clone());
                            cx.notify();
                        }),
                    ))
                    .into_any_element(),
            );
        }
        out
    }

    fn render_status_card(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let svc = s.service_state.as_ref();
        let tuning = svc.map(|v| &v.active_tuning);
        let can_act = s.service_connected && self.busy.is_none();

        let card = |accent: u32, tint: f32, icon: &'static [u8]| {
            div()
                .mt(px(16.))
                .flex()
                .items_center()
                .gap(px(14.))
                .px(px(16.))
                .py(px(14.))
                .rounded(px(14.))
                .border_1()
                .border_color(ca(accent, if tint > 0.0 { 0.26 } else { 0.0 }))
                .when(tint == 0.0, |d| d.border_color(line()).bg(card_bg()))
                .when(tint > 0.0, |d| d.bg(ca(accent, tint)))
                .child(
                    div()
                        .flex_none()
                        .size(px(38.))
                        .rounded(px(11.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(ca(accent, 0.16))
                        .child(ico(icon, 19.).text_color(c(accent))),
                )
        };
        let text = |title: String, sub: String| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(TEXT_STRONG))
                        .child(title),
                )
                .when(!sub.is_empty(), |d| {
                    d.child(
                        div()
                            .mt(px(2.))
                            .text_size(px(12.))
                            .text_color(c(MUTED))
                            .child(sub),
                    )
                })
        };
        let turn_off = |id: &'static str, cx: &mut Context<Self>| {
            button_sm(
                id,
                if self.busy == Some("reset") {
                    "Turning off…"
                } else {
                    "Turn off"
                },
                Btn::Secondary,
                can_act,
                cx.listener(|this, _, _, cx| this.reset_to_stock(cx)),
            )
        };

        if let Some(SafetyState::SafeMode { reason, profile }) = svc.map(|v| &v.safety) {
            let who = profile
                .as_ref()
                .map(|p| resolve_profile_title(Some(p), s))
                .unwrap_or_else(|| "your everyday profile".into());
            let why = match reason {
                SafeModeReason::CrashThresholdExceeded {
                    unclean_stops,
                    driver_resets,
                } => format!(
                    "{} and {} within a day while {who} was in use, so your card went back to stock \
                     and won’t be tuned automatically.",
                    plural(*unclean_stops, "crash", "crashes"),
                    plural(*driver_resets, "driver reset", "driver resets"),
                ),
                SafeModeReason::Manual => {
                    "Your card stays at stock and nothing is applied automatically until you leave \
                     safe mode."
                        .into()
                }
            };
            return card(CORAL, 0.08, icons::SHIELD)
                .child(text("Safe mode is on".into(), why))
                .child(button_sm(
                    "clear-safe",
                    "Leave safe mode",
                    Btn::Secondary,
                    can_act,
                    cx.listener(|this, _, _, cx| {
                        this.run_action(
                            "clear-safe",
                            Some("Safe mode is off. Your card stays at stock for now"),
                            cx,
                            |core| {
                                core.clear_safe_mode()
                                    .map(|_| ())
                                    .map_err(|e| e.to_string())
                            },
                        );
                    }),
                ));
        }

        match tuning {
            Some(ActiveTuningState::SessionActive { profile_id })
            | Some(ActiveTuningState::DailyActive { profile_id }) => {
                let daily = matches!(tuning, Some(ActiveTuningState::DailyActive { .. }));
                let preset = preset_for_id(&s.vetted_presets, profile_id.as_str());
                let icon = preset.map_or(icons::BOLT, |p| goal_icon(p.goal));
                let mut sub = vec![if daily {
                    "Every day".to_string()
                } else {
                    "Until reboot".to_string()
                }];
                if let Some(mv) = s.active_cap_mv {
                    sub.push(format!("capped at {mv} mV"));
                }
                if let Some(off) = s.tuner_status.as_ref().map(|t| t.memory_offset_mhz)
                    && off != 0
                {
                    sub.push(format!("memory {off:+} MHz"));
                }
                card(MINT, 0.09, icon)
                    .child(text(
                        resolve_profile_title(Some(profile_id), s),
                        sub.join(" · "),
                    ))
                    .child(turn_off("turn-off", cx))
            }
            Some(ActiveTuningState::ApplyMismatch { detail, .. }) => {
                card(AMBER, 0.08, icons::WARNING)
                    .child(text(
                        "Couldn’t confirm the new settings".into(),
                        format!(
                            "The card reported something different from what was applied. {detail}"
                        ),
                    ))
                    .child(turn_off("turn-off", cx))
            }
            _ => {
                card(SLATE, 0.0, icons::STOCK).child(text("Running at stock".into(), String::new()))
            }
        }
    }

    fn render_goals(&self, cx: &mut Context<Self>) -> Div {
        let mut goals = div().flex().gap(px(10.));
        for goal in GOALS {
            let selected = self.goal == goal;
            let (title, body) = goal_copy(goal);
            goals = goals.child(
                div()
                    .id(SharedString::from(format!("goal-{goal:?}")))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(118.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(12.))
                    .rounded(px(12.))
                    .border_1()
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.border_color(ca(CYAN, 0.65)).bg(ca(CYAN, 0.07))
                    })
                    .when(!selected, |d| {
                        d.border_color(line())
                            .bg(card_bg())
                            .hover(|s| s.border_color(line_strong()))
                    })
                    .child(
                        div()
                            .size(px(28.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if selected {
                                ca(CYAN, 0.16)
                            } else {
                                white(0.06)
                            })
                            .child(ico(goal_icon(goal), 15.).text_color(if selected {
                                c(CYAN)
                            } else {
                                c(0xB9C1CC)
                            })),
                    )
                    .when(goal == PresetGoal::PowerCutSamePerf, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(12.))
                                .right(px(10.))
                                .child(badge("Recommended", MINT)),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_STRONG))
                            .child(title),
                    )
                    .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(body))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.goal = goal;
                        cx.notify();
                    })),
            );
        }
        goals
    }

    fn render_strength(&self, cx: &mut Context<Self>) -> Div {
        let family = self.active_family();
        let preset = find_preset(
            &self.snapshot.vetted_presets,
            &family,
            self.goal,
            self.strength,
        );
        let step = STRENGTHS
            .iter()
            .position(|r| *r == self.strength)
            .unwrap_or(1);
        let (risk_color, risk_text) = risk_copy(self.strength);
        let pos = |i: usize| relative(i as f32 / 3.0);

        let mut track = div()
            .relative()
            .h(px(28.))
            .mx(px(10.))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(12.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(c(0x262D37)),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(12.))
                    .h(px(4.))
                    .w(pos(step))
                    .rounded_full()
                    .bg(c(risk_color)),
            );
        let mut labels = div().relative().h(px(20.)).mt(px(4.)).mx(px(10.));
        for (i, tier) in STRENGTHS.into_iter().enumerate() {
            let starred = find_preset(&self.snapshot.vetted_presets, &family, self.goal, tier)
                .is_some_and(|p| favorite_state(&self.snapshot, &p.id).0);
            let current = i == step;
            let done = i < step;
            let select = cx.listener(move |this: &mut MainView, _: &gpui::ClickEvent, _, cx| {
                this.strength = tier;
                cx.notify();
            });
            track = track.child(
                div()
                    .id(("stop", i))
                    .absolute()
                    .left(pos(i))
                    .cursor_pointer()
                    .rounded_full()
                    .when(current, |d| {
                        d.top(px(3.))
                            .ml(px(-11.))
                            .size(px(22.))
                            .bg(c(0xF1F5F9))
                            .shadow_md()
                    })
                    .when(!current, |d| {
                        d.top(px(6.))
                            .ml(px(-8.))
                            .size(px(16.))
                            .border_2()
                            .border_color(if done { c(risk_color) } else { c(0x3A4350) })
                            .bg(if done { c(risk_color) } else { c(0x1A2029) })
                    })
                    .on_click(select),
            );
            labels = labels.child(
                div()
                    .id(("stop-label", i))
                    .absolute()
                    .left(pos(i))
                    .ml(px(-36.))
                    .w(px(72.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(current, |d| {
                        d.font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_STRONG))
                    })
                    .when(!current, |d| d.text_color(c(MUTED)))
                    .when(starred, |d| {
                        d.child(ico(icons::STAR_FILL, 10.).text_color(c(AMBER)))
                    })
                    .child(tier.strength_label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.strength = tier;
                        cx.notify();
                    })),
            );
        }

        let specs: Vec<String> = match preset {
            Some(p) => vec![
                format!("Voltage cap  {} mV", p.max_mv),
                format!(
                    "Clock  {}",
                    p.mhz_pct.map_or("Unchanged".into(), |v| format!("{v:+}%"))
                ),
                format!(
                    "Memory  {}",
                    format_memory_short(&p.memory)
                        .map(|m| m.trim_end_matches(" VRAM").to_string())
                        .unwrap_or_else(|| "Unchanged".into())
                ),
            ],
            None => vec!["No preset for this card family".into()],
        };

        div()
            .flex()
            .flex_col()
            .rounded(px(12.))
            .border_1()
            .border_color(line())
            .bg(card_bg())
            .child(
                div()
                    .px(px(26.))
                    .pt(px(18.))
                    .pb(px(2.))
                    .child(track)
                    .child(labels),
            )
            .child(
                div()
                    .mx(px(14.))
                    .mt(px(12.))
                    .flex()
                    .items_start()
                    .gap(px(9.))
                    .px(px(11.))
                    .py(px(9.))
                    .rounded(px(9.))
                    .bg(white(0.035))
                    .text_size(px(12.))
                    .text_color(c(TEXT_SOFT))
                    .child(
                        div()
                            .mt(px(5.))
                            .size(px(8.))
                            .rounded_full()
                            .bg(c(risk_color)),
                    )
                    .child(risk_text),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(18.))
                    .px(px(16.))
                    .pt(px(10.))
                    .pb(px(14.))
                    .text_size(px(11.5))
                    .text_color(c(MUTED))
                    .children(specs),
            )
    }

    fn render_apply_row(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let svc = s.service_state.as_ref();
        let in_safe_mode = matches!(svc.map(|v| &v.safety), Some(SafetyState::SafeMode { .. }));
        let family = self.active_family();
        let preset = find_preset(&s.vetted_presets, &family, self.goal, self.strength);
        let profile = preset.and_then(preset_to_profile);
        let (active_id, active_daily) = applied_profile(s);
        let is_current =
            preset.is_some_and(|p| active_id.as_ref().is_some_and(|a| a.as_str() == p.id));
        let can_apply =
            s.service_connected && !in_safe_mode && self.busy.is_none() && profile.is_some();
        let applying = self.busy == Some("apply");

        let note = if !s.service_connected {
            Some("The hardware service isn’t running, so nothing can be applied right now.")
        } else if in_safe_mode {
            Some("Leave safe mode to apply a profile.")
        } else {
            None
        };
        let (starred, favorites_full) = preset.map_or((false, false), |p| favorite_state(s, &p.id));
        let star_id = profile.as_ref().map(|p| p.id.clone());
        let (p_try, p_daily) = (profile.clone(), profile);
        let try_done = is_current && !active_daily;
        let daily_done = is_current && active_daily;

        div()
            .mt(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(11.5))
                    .text_color(c(FAINT))
                    .children(note),
            )
            .child(star_button(
                "apply-star",
                Some(if favorites_full && !starred {
                    "Favorites full"
                } else {
                    "Favorite"
                }),
                starred,
                star_id.is_some() && (starred || !favorites_full),
                cx.listener(move |this, _, _, cx| {
                    if let Some(id) = &star_id {
                        let r = this.core.toggle_favorite(id);
                        this.local_result(r, cx);
                    }
                }),
            ))
            .child(button(
                "apply-try",
                if try_done {
                    "Trying now ✓"
                } else if applying {
                    "Applying…"
                } else {
                    "Try until reboot"
                },
                Btn::Secondary,
                can_apply && !try_done,
                cx.listener(move |this, _, _, cx| {
                    if let Some(p) = p_try.clone() {
                        this.apply(p, ApplyMode::Session, cx);
                    }
                }),
            ))
            .child(button(
                "apply-daily",
                if daily_done {
                    "Used every day ✓"
                } else {
                    "Use every day"
                },
                Btn::Primary,
                can_apply && !daily_done,
                cx.listener(move |this, _, _, cx| {
                    if let Some(p) = p_daily.clone() {
                        this.apply(p, ApplyMode::Daily, cx);
                    }
                }),
            ))
    }

    fn render_tuning_advanced(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let svc = s.service_state.as_ref();
        let is_stock = matches!(
            svc.map(|v| &v.active_tuning),
            None | Some(ActiveTuningState::Stock)
        );
        let families = preset_families(&s.vetted_presets);
        let active_family = self.active_family();

        // Card family picker.
        let open = self.family_menu_open;
        let mut menu = menu_panel()
            .absolute()
            .top(px(32.))
            .right_0()
            .w(px(300.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.family_menu_open = false;
                cx.notify();
            }));
        for (idx, fam) in families.iter().enumerate() {
            let pick = fam.clone();
            menu = menu.child(
                menu_item(
                    ("family", idx),
                    short_family_label(fam).to_string(),
                    *fam == active_family,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.selected_family = Some(pick.clone());
                        this.family_menu_open = false;
                        cx.notify();
                    }),
                ),
            );
        }
        let picker = div()
            .relative()
            .child(
                select_trigger(
                    "family-picker",
                    short_family_label(&active_family).to_string(),
                    open,
                )
                // Mouse-down (not click) so it pairs with the menu's click-outside close.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.family_menu_open = !open;
                        cx.notify();
                    }),
                ),
            )
            .when(open, |d| d.child(deferred(menu).with_priority(1)));

        // Stock reference curve.
        let ref_range = s
            .reference_curve
            .as_ref()
            .filter(|r| !r.curve.is_empty())
            .and_then(|r| {
                let min = r.curve.iter().map(|p| p.mv).min()?;
                let max = r.curve.iter().map(|p| p.mv).max()?;
                Some(format!("{min}–{max} mV"))
            });
        let ref_sub = match (s.reference_curve_captured, is_stock) {
            (true, _) => format!(
                "Your card’s factory curve is saved{}.",
                ref_range.map(|r| format!(" ({r})")).unwrap_or_default()
            ),
            (false, true) => "Not captured yet. Capture it while the card is idle and cool.".into(),
            (false, false) => "Not captured yet. Return to stock first, then capture it.".into(),
        };
        let capturing = self.busy == Some("capture-ref");

        let new_form = self.custom_form.as_ref().filter(|f| f.editing.is_none());
        let new_open = new_form.is_some();
        let mut rows: Vec<AnyElement> = vec![
            row("Card family", None, picker).into_any_element(),
            row(
                "Stock reference",
                Some(ref_sub.into()),
                button_sm(
                    "capture-ref",
                    if capturing { "Capturing…" } else { "Capture" },
                    Btn::Secondary,
                    is_stock && s.service_connected && self.busy.is_none(),
                    cx.listener(|this, _, _, cx| {
                        this.run_action(
                            "capture-ref",
                            Some("Stock reference captured"),
                            cx,
                            |core| {
                                core.capture_reference_curve(GpuSelector::Index(0))
                                    .map(|_| ())
                                    .map_err(|e| e.to_string())
                            },
                        );
                    }),
                ),
            )
            .into_any_element(),
            row(
                "Custom profiles",
                None,
                button_sm(
                    "new-custom",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(ico(icons::PLUS, 12.).text_color(c(TEXT_SOFT)))
                        .child("New profile"),
                    Btn::Secondary,
                    // Greyed out while the blank form is open right under it (its own Cancel
                    // closes it). While a profile is being edited it switches to a blank form.
                    !new_open,
                    cx.listener(|this, _, _, cx| this.open_custom_form(None, cx)),
                ),
            )
            .into_any_element(),
        ];
        if let Some(form) = new_form {
            rows.push(self.render_custom_form(form, cx).into_any_element());
        }

        let (active_id, active_daily) = applied_profile(s);
        let in_safe_mode = matches!(svc.map(|v| &v.safety), Some(SafetyState::SafeMode { .. }));
        let can_apply = self.busy.is_none() && s.service_connected && !in_safe_mode;
        for (idx, profile) in s.settings.custom_profiles.iter().enumerate() {
            let is_active = active_id.as_ref() == Some(&profile.id);
            let (p_try, p_daily, p_edit) = (profile.clone(), profile.clone(), profile.clone());
            let p_daily_now = profile.clone();
            let delete_id = profile.id.clone();
            let star_id = profile.id.clone();
            let (starred, favorites_full) = favorite_state(s, profile.id.as_str());
            let editing_this = self
                .custom_form
                .as_ref()
                .is_some_and(|f| f.editing.as_ref() == Some(&profile.id));
            let control = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(if is_active && active_daily {
                    badge("In use · every day", MINT).into_any_element()
                } else if is_active {
                    // Trying it now: one click makes it the everyday profile.
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(badge("In use · until reboot", MINT))
                        .child(button_sm(
                            ("c-daily-now", idx),
                            "Every day",
                            Btn::Secondary,
                            can_apply,
                            cx.listener(move |this, _, _, cx| {
                                this.apply(p_daily_now.clone(), ApplyMode::Daily, cx)
                            }),
                        ))
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(button_sm(
                            ("c-try", idx),
                            "Try",
                            Btn::Secondary,
                            can_apply,
                            cx.listener(move |this, _, _, cx| {
                                this.apply(p_try.clone(), ApplyMode::Session, cx)
                            }),
                        ))
                        .child(button_sm(
                            ("c-daily", idx),
                            "Every day",
                            Btn::Secondary,
                            can_apply,
                            cx.listener(move |this, _, _, cx| {
                                this.apply(p_daily.clone(), ApplyMode::Daily, cx)
                            }),
                        ))
                        .into_any_element()
                })
                .child(star_button(
                    ("c-star", idx),
                    None,
                    starred,
                    starred || !favorites_full,
                    cx.listener(move |this, _, _, cx| {
                        let r = this.core.toggle_favorite(&star_id);
                        this.local_result(r, cx);
                    }),
                ))
                .child(
                    // The pencil toggles this profile's edit form (tinted while it is open).
                    icon_button(
                        ("c-edit", idx),
                        icons::PENCIL,
                        !s.bench.running,
                        cx.listener(move |this, _, _, cx| {
                            if editing_this {
                                this.custom_form = None;
                                cx.notify();
                            } else {
                                this.open_custom_form(Some(&p_edit), cx);
                            }
                        }),
                    )
                    .when(editing_this, |d| d.bg(ca(CYAN, 0.16))),
                )
                .child(icon_button(
                    ("c-delete", idx),
                    icons::TRASH,
                    !is_active,
                    cx.listener(move |this, _, _, cx| {
                        let r = this.core.delete_custom_profile(&delete_id);
                        this.local_result(r, cx);
                    }),
                ));
            rows.push(
                row(
                    profile.name.clone(),
                    Some(profile.description.clone().into()),
                    control,
                )
                .pl(px(28.))
                .into_any_element(),
            );
            if let Some(form) = self
                .custom_form
                .as_ref()
                .filter(|f| f.editing.as_ref() == Some(&profile.id))
            {
                rows.push(self.render_custom_form(form, cx).into_any_element());
            }
        }
        grouped(rows)
    }

    fn render_custom_form(&self, form: &CustomForm, cx: &mut Context<Self>) -> Div {
        let save_note = form
            .editing
            .as_ref()
            .and_then(|id| edit_apply_mode(&self.snapshot, id))
            .map(|mode| match mode {
                ApplyMode::Session => (
                    "Save and apply",
                    "This profile is in use, so saving applies the new settings until reboot.",
                ),
                ApplyMode::Daily => (
                    "Save and use every day",
                    "This is your everyday profile, so saving applies the new settings and uses \
                     them every day.",
                ),
            });
        // A label (with an optional faint hint) over an input of a width that suits its value.
        let field =
            |label: &'static str, hint: Option<&'static str>, width: f32, input: AnyElement| {
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(5.))
                    .w(px(width))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .text_size(px(11.5))
                            .child(div().text_color(c(MUTED)).child(label))
                            .children(hint.map(|h| div().text_color(c(FAINT)).child(h))),
                    )
                    .child(input)
            };
        let entity = cx.entity();
        let mem_options: Vec<(MemMode, SharedString)> = vec![
            (MemMode::Stock, "Unchanged".into()),
            (MemMode::OffsetMhz, "MHz".into()),
            (MemMode::OffsetPct, "%".into()),
        ];
        let mem_picker = segmented(
            "mem-mode",
            &mem_options,
            form.mem_mode,
            true,
            move |mode, _, cx| {
                entity.update(cx, |this, cx| {
                    if let Some(f) = this.custom_form.as_mut() {
                        f.mem_mode = mode;
                        f.mem_val
                            .update(cx, |field, cx| field.set_suffix(mem_unit(mode), cx));
                    }
                    cx.notify();
                });
            },
        );

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .mx(px(14.))
            .my(px(10.))
            .p(px(14.))
            .rounded(px(10.))
            .border_1()
            .border_color(line_strong())
            .bg(white(0.025))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(16.))
                    .gap_y(px(12.))
                    .child(field(
                        "Name",
                        None,
                        240.,
                        form.name.clone().into_any_element(),
                    ))
                    .child(field(
                        "Voltage cap",
                        Some("400–1200"),
                        120.,
                        form.mv.clone().into_any_element(),
                    ))
                    .child(field(
                        "Clock at the cap",
                        Some("optional"),
                        140.,
                        form.mhz.clone().into_any_element(),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(MUTED))
                            .child("Memory"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(10.))
                            .child(mem_picker)
                            .when(form.mem_mode != MemMode::Stock, |d| {
                                d.child(div().flex_none().w(px(110.)).child(form.mem_val.clone()))
                            }),
                    ),
            )
            .when_some(form.error.clone(), |d, err| d.child(error_line(err)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .text_color(c(FAINT))
                            .children(save_note.map(|(_, note)| note)),
                    )
                    .child(button_sm(
                        "custom-cancel",
                        "Cancel",
                        Btn::Secondary,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.custom_form = None;
                            cx.notify();
                        }),
                    ))
                    .child(button_sm(
                        "custom-save",
                        save_note.map_or("Save profile", |(label, _)| label),
                        Btn::Primary,
                        save_note.is_none() || self.busy.is_none(),
                        cx.listener(|this, _, _, cx| this.submit_custom_form(cx)),
                    )),
            )
    }
}

/// The unit shown in the memory offset field.
fn mem_unit(mode: MemMode) -> &'static str {
    match mode {
        MemMode::OffsetPct => "%",
        MemMode::Stock | MemMode::OffsetMhz => "MHz",
    }
}

/// The profile applied right now (confirmed by read-back) and whether it is the everyday one.
pub fn applied_profile(s: &DesktopStateSnapshot) -> (Option<ProfileId>, bool) {
    match s.service_state.as_ref().map(|v| &v.active_tuning) {
        Some(ActiveTuningState::SessionActive { profile_id }) => (Some(profile_id.clone()), false),
        Some(ActiveTuningState::DailyActive { profile_id }) => (Some(profile_id.clone()), true),
        _ => (None, false),
    }
}

/// How saving an edited custom profile must apply it: the way it is applied now, or as the
/// everyday profile when it is the stored one (else the service would keep applying the old
/// settings at sign-in). `None`: it isn't in use, so saving only stores it.
pub fn edit_apply_mode(s: &DesktopStateSnapshot, id: &ProfileId) -> Option<ApplyMode> {
    let svc = s.service_state.as_ref();
    edit_apply_mode_for(
        svc.map(|v| &v.active_tuning),
        svc.and_then(|v| v.daily_profile.as_ref()).map(|p| &p.id),
        id,
    )
}

fn edit_apply_mode_for(
    active: Option<&ActiveTuningState>,
    daily: Option<&ProfileId>,
    id: &ProfileId,
) -> Option<ApplyMode> {
    match active {
        Some(ActiveTuningState::DailyActive { profile_id }) if profile_id == id => {
            Some(ApplyMode::Daily)
        }
        Some(ActiveTuningState::SessionActive { profile_id }) if profile_id == id => {
            Some(ApplyMode::Session)
        }
        _ => (daily == Some(id)).then_some(ApplyMode::Daily),
    }
}

/// Text for the custom profile form's fields.
#[derive(Debug, PartialEq)]
pub struct CustomFields {
    pub name: String,
    pub mv: String,
    pub mhz: String,
    pub mem_mode: MemMode,
    pub mem_val: String,
}

impl CustomFields {
    /// The example a new profile starts from.
    fn example() -> Self {
        Self {
            name: "Quiet 925 mV".into(),
            mv: "925".into(),
            mhz: String::new(),
            mem_mode: MemMode::Stock,
            mem_val: "0".into(),
        }
    }

    /// The fields of a saved custom profile, so saving them unchanged gives the same profile.
    pub fn from_profile(p: &TuningProfile) -> Self {
        let (mv, mhz) = match p.curve {
            CurveSpec::Custom { max_mv, mhz_at_max } => (
                max_mv.to_string(),
                mhz_at_max.map(|m| m.to_string()).unwrap_or_default(),
            ),
            _ => (String::new(), String::new()),
        };
        let (mem_mode, mem_val) = match p.memory {
            MemorySpec::Stock => (MemMode::Stock, "0".to_string()),
            MemorySpec::OffsetMhz(v) => (MemMode::OffsetMhz, v.to_string()),
            MemorySpec::OffsetPct(v) => (MemMode::OffsetPct, v.to_string()),
        };
        Self {
            name: p.name.clone(),
            mv,
            mhz,
            mem_mode,
            mem_val,
        }
    }
}

/// Whether `id` is starred, and whether every favorite slot is taken.
pub fn favorite_state(s: &DesktopStateSnapshot, id: &str) -> (bool, bool) {
    let slots = &s.settings.favorite_profiles;
    (
        slots.iter().flatten().any(|f| f.as_str() == id),
        slots.iter().all(Option::is_some),
    )
}

fn plural(n: u32, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

pub(crate) fn goal_icon(goal: PresetGoal) -> &'static [u8] {
    match goal {
        PresetGoal::PowerCutSamePerf => icons::LEAF,
        PresetGoal::DeepPowerCut => icons::SNOW,
        PresetGoal::PerfBoost => icons::BOLT,
    }
}

// ---------------------------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------------------------

/// Plain-language title and description for a goal.
pub fn goal_copy(goal: PresetGoal) -> (&'static str, &'static str) {
    match goal {
        PresetGoal::PowerCutSamePerf => (
            goal.title(),
            "Keeps your performance. Cuts power, heat and fan noise.",
        ),
        PresetGoal::DeepPowerCut => (
            goal.title(),
            "The biggest drop in heat and noise, for a small loss in speed.",
        ),
        PresetGoal::PerfBoost => (
            goal.title(),
            "A little extra performance from higher clocks and faster memory.",
        ),
    }
}

/// Colour and plain-language risk explanation for a step.
pub fn risk_copy(risk: PresetRiskTier) -> (u32, &'static str) {
    match risk {
        PresetRiskTier::Low => (MINT, "Very safe. Works on nearly every card."),
        PresetRiskTier::Moderate => (MINT, "Safe on most cards. A good place to start."),
        PresetRiskTier::High => (
            AMBER,
            "Works on many cards. Try it for a while before using it every day.",
        ),
        PresetRiskTier::VeryHigh => (
            CORAL,
            "Only some cards can handle this, and games may crash. Try it first.",
        ),
    }
}

/// Catalog entry for a profile id, if it is a vetted preset.
pub fn preset_for_id<'a>(presets: &'a [VettedPresetDto], id: &str) -> Option<&'a VettedPresetDto> {
    presets.iter().find(|p| p.id == id)
}

/// The vetted preset for a family, goal and step.
pub fn find_preset<'a>(
    presets: &'a [VettedPresetDto],
    family: &str,
    goal: PresetGoal,
    risk: PresetRiskTier,
) -> Option<&'a VettedPresetDto> {
    presets
        .iter()
        .find(|p| p.family == family && p.goal == goal && p.risk == risk)
}

/// Unique families in catalog order.
pub fn preset_families(presets: &[VettedPresetDto]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in presets {
        if !out.contains(&p.family) {
            out.push(p.family.clone());
        }
    }
    out
}

/// Best-guess preset family for the detected GPU name.
pub fn guess_family_for_gpu(gpu_name: Option<&str>, families: &[String]) -> String {
    let first = families.first().cloned().unwrap_or_default();
    let Some(name) = gpu_name.filter(|n| !n.is_empty()) else {
        return first;
    };
    let compact: String = name
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let find = |pred: &dyn Fn(&str) -> bool| {
        families
            .iter()
            .find(|f| pred(&f.to_lowercase()))
            .cloned()
            .unwrap_or_else(|| first.clone())
    };
    if compact.contains("5050") {
        find(&|f| f.contains("5050"))
    } else if compact.contains("rtx50") {
        find(&|f| f.contains("rtx 50") && f.contains("gddr7"))
    } else if compact.contains("rtx4060") {
        find(&|f| f.contains("4060"))
    } else if compact.contains("rtx40") {
        find(&|f| f.contains("4070"))
    } else if compact.contains("rtx3080ti") || compact.contains("rtx3090") {
        find(&|f| f.contains("3090"))
    } else if compact.contains("rtx3070ti") || compact.contains("rtx3080") {
        find(&|f| f.contains("3070 ti"))
    } else if compact.contains("rtx30") {
        find(&|f| f.contains("3050"))
    } else if compact.contains("rtx20") {
        find(&|f| f.contains("rtx 20"))
    } else {
        first
    }
}

/// `"RTX 40 series (Ada) - 4070, …"` → `"RTX 40 series (Ada)"`.
pub fn short_family_label(family: &str) -> &str {
    match family.find(" - ") {
        Some(i) if i > 0 => &family[..i],
        _ => family,
    }
}

/// Friendly name for a vetted preset, e.g. "Same speed, less heat · Balanced".
pub fn human_preset_name(preset: &VettedPresetDto) -> String {
    format!(
        "{} · {}",
        goal_copy(preset.goal).0,
        preset.risk.strength_label()
    )
}

/// Display title for a profile id: preset name, custom name, Daily name, or the raw id.
pub fn resolve_profile_title(id: Option<&ProfileId>, s: &DesktopStateSnapshot) -> String {
    let Some(id) = id else {
        return "Stock".into();
    };
    if let Some(p) = preset_for_id(&s.vetted_presets, id.as_str()) {
        return human_preset_name(p);
    }
    if let Some(p) = s.settings.custom_profiles.iter().find(|p| &p.id == id) {
        return p.name.clone();
    }
    if let Some(daily) = s
        .service_state
        .as_ref()
        .and_then(|v| v.daily_profile.as_ref())
        .filter(|d| &d.id == id)
    {
        // Strip a trailing "(id)" that CLI-generated names may carry.
        let name = daily.name.trim();
        let stripped = match (name.rfind('('), name.ends_with(')')) {
            (Some(i), true) => name[..i].trim(),
            _ => name,
        };
        return if stripped.is_empty() {
            daily.name.clone()
        } else {
            stripped.to_string()
        };
    }
    id.as_str().to_string()
}

pub fn format_memory_short(mem: &MemorySpec) -> Option<String> {
    match *mem {
        MemorySpec::Stock => None,
        MemorySpec::OffsetMhz(0) => None,
        MemorySpec::OffsetMhz(v) => Some(format!("{v:+} MHz VRAM")),
        MemorySpec::OffsetPct(0.0) => None,
        MemorySpec::OffsetPct(v) => Some(format!("{}{v}% VRAM", if v > 0.0 { "+" } else { "" })),
    }
}

/// Typed profile for a vetted preset (None if the id is not in the catalog).
pub fn preset_to_profile(preset: &VettedPresetDto) -> Option<TuningProfile> {
    Some(TuningProfile {
        id: ProfileId::new(preset.id.clone()).ok()?,
        name: human_preset_name(preset),
        description: format!(
            "{} · {} mV cap",
            short_family_label(&preset.family),
            preset.max_mv
        ),
        gpu: GpuSelector::Index(0),
        curve: CurveSpec::Preset {
            preset_id: PresetId::new(preset.id.clone()).ok()?,
        },
        memory: preset.memory,
    })
}

/// Every profile ID in use or remembered anywhere (custom profiles, vetted presets, favorites,
/// the service's everyday and applied profiles), so a new profile never takes over another
/// profile's favorites, results or everyday slot.
fn taken_profile_ids(s: &DesktopStateSnapshot) -> HashSet<String> {
    let mut taken: HashSet<String> = s
        .settings
        .custom_profiles
        .iter()
        .map(|p| p.id.as_str().to_string())
        .chain(s.vetted_presets.iter().map(|p| p.id.clone()))
        .chain(
            s.settings
                .favorite_profiles
                .iter()
                .flatten()
                .map(|id| id.as_str().to_string()),
        )
        .collect();
    taken.insert("stock".into());
    if let Some(svc) = &s.service_state {
        if let Some(daily) = &svc.daily_profile {
            taken.insert(daily.id.as_str().to_string());
        }
        match &svc.active_tuning {
            ActiveTuningState::Stock => {}
            ActiveTuningState::SessionActive { profile_id }
            | ActiveTuningState::DailyActive { profile_id }
            | ActiveTuningState::ApplyMismatch { profile_id, .. } => {
                taken.insert(profile_id.as_str().to_string());
            }
        }
    }
    taken
}

/// The longest profile ID (`ProfileId`: `[a-z0-9-]{1,48}`).
const PROFILE_ID_MAX: usize = 48;

/// A new custom profile's ID, made from its name: ASCII letters (lowercased) and digits are
/// kept, every other run of characters becomes one hyphen. `-2`, `-3`, … are added until
/// `taken` says no, and a name with no usable characters gives `custom`.
pub fn profile_id_from_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut slug = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    let base = if slug.is_empty() { "custom" } else { slug };
    let fit = |suffix: &str| {
        let room = PROFILE_ID_MAX - suffix.len();
        let head = base[..base.len().min(room)].trim_end_matches('-');
        format!("{head}{suffix}")
    };
    let first = fit("");
    if !taken(&first) {
        return first;
    }
    (2u32..)
        .map(|n| fit(&format!("-{n}")))
        .find(|id| !taken(id))
        .unwrap_or(first)
}

/// Validate the custom-profile form (the backend and service validate again).
pub fn build_custom_profile(
    id: &str,
    name: &str,
    mv: &str,
    mhz: &str,
    mem_mode: MemMode,
    mem_val: &str,
) -> Result<TuningProfile, String> {
    let id = id.trim().to_lowercase();
    let profile_id =
        ProfileId::new(id).map_err(|_| "Couldn't make an ID for this profile.".to_string())?;
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the profile a name.".into());
    }
    let mv: u32 = mv
        .trim()
        .parse()
        .ok()
        .filter(|v| (400..=1200).contains(v))
        .ok_or("The voltage cap must be between 400 and 1200 mV.")?;
    let mhz = match mhz.trim() {
        "" => None,
        raw => Some(
            raw.parse::<u32>()
                .ok()
                .filter(|v| (200..=4000).contains(v))
                .ok_or("The clock must be between 200 and 4000 MHz.")?,
        ),
    };
    let memory = match mem_mode {
        MemMode::Stock => MemorySpec::Stock,
        MemMode::OffsetMhz => MemorySpec::OffsetMhz(
            mem_val
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or("The memory offset must be a number.")?
                .round() as i32,
        ),
        MemMode::OffsetPct => MemorySpec::OffsetPct(
            mem_val
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or("The memory offset must be a number.")?,
        ),
    };
    let mut description = format!("{mv} mV cap");
    if let Some(m) = mhz {
        description.push_str(&format!(" @ {m} MHz"));
    }
    if let Some(mem) = format_memory_short(&memory) {
        description.push_str(&format!(" · {mem}"));
    }
    Ok(TuningProfile {
        id: profile_id,
        name: name.to_string(),
        description,
        gpu: GpuSelector::Index(0),
        curve: CurveSpec::Custom {
            max_mv: mv,
            mhz_at_max: mhz,
        },
        memory,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_a_custom_profile_round_trips_its_fields() {
        for (mhz, mem_mode, mem_val) in [
            ("2850", MemMode::Stock, "0"),
            ("", MemMode::OffsetMhz, "-250"),
            ("2600", MemMode::OffsetPct, "1.5"),
        ] {
            let p =
                build_custom_profile("uv-900", "UV 900", "900", mhz, mem_mode, mem_val).unwrap();
            let f = CustomFields::from_profile(&p);
            let again = build_custom_profile(
                p.id.as_str(),
                &f.name,
                &f.mv,
                &f.mhz,
                f.mem_mode,
                &f.mem_val,
            )
            .unwrap();
            assert_eq!(again, p);
        }
    }

    #[test]
    fn saving_an_edited_profile_applies_it_the_way_it_is_used() {
        let id = ProfileId::new("uv-900").unwrap();
        let other = ProfileId::new("other").unwrap();
        let session = |p: &ProfileId| ActiveTuningState::SessionActive {
            profile_id: p.clone(),
        };
        let daily = |p: &ProfileId| ActiveTuningState::DailyActive {
            profile_id: p.clone(),
        };
        // Not in use: only saved.
        assert_eq!(
            edit_apply_mode_for(Some(&ActiveTuningState::Stock), None, &id),
            None
        );
        assert_eq!(
            edit_apply_mode_for(Some(&session(&other)), Some(&other), &id),
            None
        );
        // Tried until reboot: applied the same way.
        assert_eq!(
            edit_apply_mode_for(Some(&session(&id)), Some(&other), &id),
            Some(ApplyMode::Session)
        );
        // The everyday profile, applied or turned off for now: applied as everyday, so the
        // service doesn't keep the old settings for the next sign-in.
        assert_eq!(
            edit_apply_mode_for(Some(&daily(&id)), Some(&id), &id),
            Some(ApplyMode::Daily)
        );
        assert_eq!(
            edit_apply_mode_for(Some(&ActiveTuningState::Stock), Some(&id), &id),
            Some(ApplyMode::Daily)
        );
    }

    fn families() -> Vec<String> {
        preset_families(&VettedPresetDto::all())
    }

    #[test]
    fn family_guess_matches_detected_gpu() {
        let fams = families();
        assert!(guess_family_for_gpu(Some("NVIDIA GeForce RTX 4070 Ti"), &fams).contains("4070"));
        assert!(guess_family_for_gpu(Some("NVIDIA GeForce RTX 4060"), &fams).contains("4060"));
        assert!(guess_family_for_gpu(Some("NVIDIA GeForce RTX 3090"), &fams).contains("3090"));
        assert!(guess_family_for_gpu(Some("NVIDIA GeForce RTX 3080"), &fams).contains("3070 Ti"));
        assert_eq!(guess_family_for_gpu(None, &fams), fams[0]);
        assert_eq!(guess_family_for_gpu(Some("Quadro P400"), &fams), fams[0]);
    }

    #[test]
    fn family_label_drops_model_list() {
        assert_eq!(
            short_family_label("RTX 40 series (Ada) - 4070, 4070 Ti, 4080, 4090"),
            "RTX 40 series (Ada)"
        );
        assert_eq!(short_family_label("Plain"), "Plain");
    }

    #[test]
    fn every_family_has_all_goals_and_strengths() {
        let presets = VettedPresetDto::all();
        for fam in families() {
            for goal in GOALS {
                for risk in STRENGTHS {
                    assert!(
                        find_preset(&presets, &fam, goal, risk).is_some(),
                        "{fam} {goal:?} {risk:?} missing"
                    );
                }
            }
        }
    }

    #[test]
    fn every_catalog_preset_maps_to_a_typed_profile() {
        for preset in VettedPresetDto::all() {
            let p = preset_to_profile(&preset).expect("catalog preset id must be valid");
            assert!(matches!(p.curve, CurveSpec::Preset { .. }));
            assert!(p.name.contains(" · "));
        }
    }

    #[test]
    fn strength_labels_are_plain_words() {
        let labels: Vec<_> = STRENGTHS.iter().map(|r| r.strength_label()).collect();
        assert_eq!(labels, ["Gentle", "Balanced", "Strong", "Max"]);
        assert_eq!(risk_copy(PresetRiskTier::VeryHigh).0, CORAL);
    }

    #[test]
    fn a_new_profile_id_is_made_from_its_name_and_never_reuses_one() {
        let none = |_: &str| false;
        assert_eq!(profile_id_from_name("Quiet 925 mV", none), "quiet-925-mv");
        assert_eq!(
            profile_id_from_name("  Trying 2850MHz @ 840mV!  ", none),
            "trying-2850mhz-840mv"
        );
        assert_eq!(profile_id_from_name("Låg ström", none), "l-g-str-m");
        assert_eq!(profile_id_from_name("★★★", none), "custom");
        assert_eq!(profile_id_from_name("", none), "custom");

        let taken = ["uv-900", "uv-900-2", "custom"];
        let is_taken = |id: &str| taken.contains(&id);
        assert_eq!(profile_id_from_name("UV 900", is_taken), "uv-900-3");
        assert_eq!(profile_id_from_name("?", is_taken), "custom-2");

        let long = "a".repeat(60);
        let id = profile_id_from_name(&long, none);
        assert_eq!(id.len(), PROFILE_ID_MAX);
        let next = profile_id_from_name(&long, |s| s == id);
        assert_eq!(next, format!("{}-2", "a".repeat(PROFILE_ID_MAX - 2)));
        // A cut that ends on a hyphen doesn't leave two in a row.
        let hyphen_at_cut = format!("{} b", "a".repeat(45));
        let id = profile_id_from_name(&hyphen_at_cut, none);
        let next = profile_id_from_name(&hyphen_at_cut, |s| s == id);
        assert_eq!(next, format!("{}-2", "a".repeat(45)));
        for id in [&id, &next] {
            assert!(ProfileId::new(id.clone()).is_ok(), "{id}");
        }
    }

    #[test]
    fn custom_profile_validation_rules() {
        let ok = build_custom_profile(
            "Quiet-925mv",
            " Quiet ",
            "925",
            "",
            MemMode::OffsetMhz,
            "500",
        )
        .unwrap();
        assert_eq!(ok.id.as_str(), "quiet-925mv");
        assert_eq!(ok.name, "Quiet");
        assert_eq!(ok.description, "925 mV cap · +500 MHz VRAM");
        assert_eq!(ok.memory, MemorySpec::OffsetMhz(500));

        assert!(build_custom_profile("bad id", "n", "925", "", MemMode::Stock, "").is_err());
        assert!(build_custom_profile("ok", "  ", "925", "", MemMode::Stock, "").is_err());
        assert!(build_custom_profile("ok", "n", "399", "", MemMode::Stock, "").is_err());
        assert!(build_custom_profile("ok", "n", "925", "100", MemMode::Stock, "").is_err());
        let with_clock =
            build_custom_profile("ok", "n", "925", "2700", MemMode::Stock, "").unwrap();
        assert_eq!(with_clock.description, "925 mV cap @ 2700 MHz");
    }

    #[test]
    fn memory_formatting() {
        assert_eq!(format_memory_short(&MemorySpec::Stock), None);
        assert_eq!(format_memory_short(&MemorySpec::OffsetMhz(0)), None);
        assert_eq!(
            format_memory_short(&MemorySpec::OffsetMhz(-200)).as_deref(),
            Some("-200 MHz VRAM")
        );
        assert_eq!(
            format_memory_short(&MemorySpec::OffsetPct(5.0)).as_deref(),
            Some("+5% VRAM")
        );
    }

    #[test]
    fn plural_wording() {
        assert_eq!(plural(1, "crash", "crashes"), "1 crash");
        assert_eq!(plural(2, "crash", "crashes"), "2 crashes");
    }
}
