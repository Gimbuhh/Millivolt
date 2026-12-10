//! Tuning page: what is applied now, a goal picker, a four-step "how far" control over the
//! vetted preset risk tiers, Try/Every-day apply buttons, and an Advanced section for the card
//! family, the stock reference curve and custom profiles.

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

/// Open "New profile" form. Fields are entities so they keep caret/focus state.
pub struct CustomForm {
    pub name: Entity<TextField>,
    pub id: Entity<TextField>,
    pub mv: Entity<TextField>,
    pub mhz: Entity<TextField>,
    pub mem_val: Entity<TextField>,
    pub mem_mode: MemMode,
    pub error: Option<String>,
    _submit: Vec<Subscription>,
}

const GOALS: [PresetGoal; 3] = [
    PresetGoal::PowerCutSamePerf,
    PresetGoal::DeepPowerCut,
    PresetGoal::PerfBoost,
];
const STRENGTHS: [PresetRiskTier; 4] = [
    PresetRiskTier::Low,
    PresetRiskTier::Moderate,
    PresetRiskTier::High,
    PresetRiskTier::VeryHigh,
];

impl MainView {
    fn open_custom_form(&mut self, cx: &mut Context<Self>) {
        let name = cx.new(|cx| TextField::new(cx, "Quiet 925 mV", "").max_chars(48));
        let id = cx.new(|cx| {
            TextField::new(cx, "quiet-925mv", "")
                .max_chars(48)
                .monospace()
        });
        let mv = cx.new(|cx| TextField::new(cx, "925", "").digits(4));
        let mhz = cx.new(|cx| TextField::new(cx, "", "Automatic").digits(4));
        let mem_val = cx.new(|cx| TextField::new(cx, "0", "").signed_number());
        let submit = [&name, &id, &mv, &mhz, &mem_val]
            .into_iter()
            .map(|f| cx.subscribe(f, |this, _, _: &Submit, cx| this.submit_custom_form(cx)))
            .collect();
        self.custom_form = Some(CustomForm {
            name,
            id,
            mv,
            mhz,
            mem_val,
            mem_mode: MemMode::Stock,
            error: None,
            _submit: submit,
        });
        cx.notify();
    }

    fn submit_custom_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.custom_form.as_mut() else {
            return;
        };
        let built = build_custom_profile(
            form.id.read(cx).text(),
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
        match self.core.save_custom_profile(profile) {
            Ok(_) => {
                self.custom_form = None;
                self.show_notice("Profile saved", cx);
                self.refresh(cx);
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
            ApplyMode::Session => "Applied until you restart",
            ApplyMode::Daily => "Applied, and will be used every day",
        };
        self.run_action("apply", Some(ok), cx, move |core| {
            core.apply_profile(profile, mode)
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
    }

    fn active_family(&self) -> String {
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
                    .child(if s.service_protocol_mismatch.is_some() {
                        let (_, title, body) = crate::widgets::service_unavailable_text(s);
                        banner_text(title, body, CORAL_SOFT)
                    } else {
                        banner_text(
                            "The hardware service isn’t running",
                            s.service_error.clone().unwrap_or_else(|| {
                                "Start MillivoltHwService to apply profiles or change startup \
                                 settings."
                                    .into()
                            }),
                            CORAL_SOFT,
                        )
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
                    "Until restart".to_string()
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
                    "Try until restart"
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
                        .child(
                            ico(
                                if self.custom_form.is_some() {
                                    icons::X
                                } else {
                                    icons::PLUS
                                },
                                12.,
                            )
                            .text_color(c(TEXT_SOFT)),
                        )
                        .child(if self.custom_form.is_some() {
                            "Cancel"
                        } else {
                            "New profile"
                        }),
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        if this.custom_form.take().is_none() {
                            this.open_custom_form(cx);
                        }
                        cx.notify();
                    }),
                ),
            )
            .into_any_element(),
        ];
        if let Some(form) = &self.custom_form {
            rows.push(self.render_custom_form(form, cx).into_any_element());
        }

        let (active_id, active_daily) = applied_profile(s);
        let in_safe_mode = matches!(svc.map(|v| &v.safety), Some(SafetyState::SafeMode { .. }));
        let can_apply = self.busy.is_none() && s.service_connected && !in_safe_mode;
        for (idx, profile) in s.settings.custom_profiles.iter().enumerate() {
            let is_active = active_id.as_ref() == Some(&profile.id);
            let (p_try, p_daily) = (profile.clone(), profile.clone());
            let delete_id = profile.id.clone();
            let star_id = profile.id.clone();
            let (starred, favorites_full) = favorite_state(s, profile.id.as_str());
            let control = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(if is_active {
                    badge(
                        if active_daily {
                            "In use · every day"
                        } else {
                            "In use · until restart"
                        },
                        MINT,
                    )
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
        }
        grouped(rows)
    }

    fn render_custom_form(&self, form: &CustomForm, cx: &mut Context<Self>) -> Div {
        let field = |label: &'static str, input: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .flex_1()
                .min_w(px(150.))
                .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(label))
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
                    .gap(px(12.))
                    .child(field("Name", form.name.clone().into_any_element()))
                    .child(field(
                        "Short ID (a–z, 0–9, -)",
                        form.id.clone().into_any_element(),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(12.))
                    .child(field(
                        "Voltage cap (400–1200 mV)",
                        form.mv.clone().into_any_element(),
                    ))
                    .child(field(
                        "Clock at the cap (MHz)",
                        form.mhz.clone().into_any_element(),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(12.))
                    .child(field("Memory", mem_picker.into_any_element()))
                    .when(form.mem_mode != MemMode::Stock, |d| {
                        d.child(field(
                            if form.mem_mode == MemMode::OffsetMhz {
                                "Memory offset (MHz)"
                            } else {
                                "Memory offset (%)"
                            },
                            form.mem_val.clone().into_any_element(),
                        ))
                    }),
            )
            .when_some(form.error.clone(), |d, err| d.child(error_line(err)))
            .child(div().flex().justify_end().child(button_sm(
                "custom-save",
                "Save profile",
                Btn::Primary,
                true,
                cx.listener(|this, _, _, cx| this.submit_custom_form(cx)),
            )))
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

fn goal_icon(goal: PresetGoal) -> &'static [u8] {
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
    let profile_id = ProfileId::new(id).map_err(|_| {
        "The short ID can use lowercase letters, digits and hyphens (1–48 characters).".to_string()
    })?;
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
