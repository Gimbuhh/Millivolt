//! Tuning page: what is applied now, a goal picker, a four-step "how far" control over the
//! vetted preset risk tiers, Try/Every-day apply buttons, custom profiles with Import and Export,
//! and an Advanced section for the card family and the stock reference curve.

mod focus;
pub(crate) use focus::FocusCurve;
use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, IntoElement, SharedString, Subscription, div,
    prelude::*, px, relative,
};
use millivolt_desktop_core::core::{
    DesktopStateSnapshot, VettedPresetDto, free_profile_id, taken_profile_ids,
};
use millivolt_desktop_core::preset_families::{
    guess_family_for_gpu, preset_families, short_family_label,
};
use millivolt_shared::{
    ActiveTuningState, ApplyMode, CollectionView, CurveSpec, GpuSelector, MemorySpec, PresetGoal,
    PresetId, PresetRiskTier, ProfileId, SafeModeReason, SafetyState, StorageHealth, TuningProfile,
};

use crate::text_field::{Submit, TextField};
use crate::theme::{
    AMBER, AMBER_TEXT, CORAL, CORAL_SOFT, SLATE, c, ca, cyan, faint, line, line_strong, mint,
    muted, text, text_soft, text_strong, white,
};
use crate::view::{MainView, NavTab};
use crate::widgets::{
    Btn, DragGhost, ICO_HOST, REORDER_CURSOR, badge, banner, banner_text, button, button_sm,
    button_sm_with_icon, card_bg, centered_text, disclosure, dropdown, error_line, grouped, ico,
    ico_hover, icon_button_md, icons, menu_item, menu_panel, page_header, row, row_with_badge,
    section_label, segmented, segmented_sm, select_trigger, star_button, star_button_md,
};

/// Value carried while a custom profile row is being dragged to reorder.
#[derive(Clone)]
struct DraggedProfile(ProfileId);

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
    history_open: bool,
    pub name: Entity<TextField>,
    pub mv: Entity<TextField>,
    pub mhz: Entity<TextField>,
    pub mem_val: Entity<TextField>,
    pub mem_mode: MemMode,
    pub error: Option<String>,
    /// Frames left to scroll the page so the whole form shows: set when the form opens.
    reveal: std::rc::Rc<std::cell::Cell<u8>>,
    _submit: Vec<Subscription>,
}

pub(crate) const GOALS: [PresetGoal; 3] = [
    PresetGoal::DeepPowerCut,
    PresetGoal::PowerCutSamePerf,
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
        if existing.is_none() {
            self.profile_scroll.set_offset(gpui::point(px(0.), px(0.)));
        }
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
            history_open: false,
            editing: existing.map(|p| p.id.clone()),
            name,
            mv,
            mhz,
            mem_val,
            mem_mode: f.mem_mode,
            error: None,
            reveal: std::rc::Rc::new(std::cell::Cell::new(3)),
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
                let s = &self.snapshot;
                let taken = taken_profile_ids(&s.settings, s.service_state.as_ref());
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
        let built = built.and_then(|mut p| {
            if let Some(old) = self
                .snapshot
                .settings
                .custom_profiles
                .iter()
                .find(|old| Some(&old.id) == editing.as_ref())
                && matches!(old.curve, CurveSpec::AdaptiveV1 { .. })
            {
                let CurveSpec::Custom {
                    max_mv,
                    mhz_at_max: Some(mhz_at_max),
                } = p.curve
                else {
                    return Err("Adaptive profiles require an explicit clock.".into());
                };
                let r = self
                    .snapshot
                    .reference_curve
                    .as_ref()
                    .ok_or("Missing reference curve.")?;
                p.curve = millivolt_shared::adaptive::request(r, max_mv, mhz_at_max)
                    .map_err(|e| e.to_string())?;
                millivolt_shared::adaptive::generate(r, &p).map_err(|e| e.to_string())?;
            }
            Ok(p)
        });
        let profile = match built {
            Ok(p) => p,
            Err(err) => {
                form.error = Some(err);
                cx.notify();
                return;
            }
        };
        // Editing a profile that is in use (or the everyday one) applies the new settings the
        // same way, so the card and the service's copy never keep the old ones (the save
        // button says so, an explicit apply).
        let reapply = editing
            .as_ref()
            .and_then(|id| edit_apply_mode(&self.snapshot, id));
        self.background_action(
            "save-profile",
            cx,
            move |core| {
                core.save_custom_profile(profile.clone())?;
                Ok(profile)
            },
            move |this, profile, cx| {
                this.custom_form = None;
                match reapply {
                    Some(mode) => this.apply(profile, mode, cx),
                    None => this.show_notice("Profile saved", cx),
                }
            },
        );
    }

    pub(crate) fn apply(
        &mut self,
        profile: TuningProfile,
        mode: ApplyMode,
        cx: &mut Context<Self>,
    ) {
        self.confirm_daily = None;
        if mode == ApplyMode::Daily
            && !profile.is_stock()
            && self.stress_evidence(&profile).is_some_and(|e| !e.passed)
        {
            self.confirm_daily = Some(profile);
            cx.notify();
            return;
        }
        self.apply_confirmed(profile, mode, cx);
    }

    pub(crate) fn apply_confirmed(
        &mut self,
        profile: TuningProfile,
        mode: ApplyMode,
        cx: &mut Context<Self>,
    ) {
        let ok = match mode {
            ApplyMode::Session => "Applied until you reboot",
            ApplyMode::Daily if profile.is_stock() => "Everyday profile turned off",
            ApplyMode::Daily => "Applied and saved as your everyday profile",
        };
        self.run_action("apply", Some(ok), cx, move |core| {
            core.apply_profile(profile, mode)
                .map(|_| ())
                .map_err(|e| match e {
                    // Already written for users; "validation error:" adds nothing.
                    millivolt_shared::ServiceError::Validation { message } => message,
                    e => e.to_string(),
                })
        });
    }

    /// Turn off the everyday profile while keeping `profile` active until reboot.
    fn switch_daily_to_try(&mut self, profile: TuningProfile, cx: &mut Context<Self>) {
        self.run_action(
            "apply",
            Some("Everyday profile turned off. Still active until you reboot."),
            cx,
            move |core| {
                core.apply_profile(
                    millivolt_desktop_core::core::stock_profile(),
                    ApplyMode::Daily,
                )
                .map_err(|e| e.to_string())?;
                core.apply_profile(profile, ApplyMode::Session)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
        );
    }

    /// Save the custom profiles and favorites to a file the user picks (any folder, such as
    /// one a cloud drive syncs).
    pub(crate) fn export_profiles(&mut self, owner: isize, cx: &mut Context<Self>) {
        let suggested = self.core.default_profiles_export_path();
        self.pick_save_path(
            owner,
            suggested,
            "Millivolt profiles (*.json)",
            cx,
            |this, path, cx| this.export_result(this.core.export_profiles(&path), cx),
        );
    }

    /// Save one custom profile (with its history and stress-test pass) to a file.
    fn export_one_profile(
        &mut self,
        owner: isize,
        profile: &TuningProfile,
        cx: &mut Context<Self>,
    ) {
        let suggested = self.core.default_profile_export_path(profile);
        let id = profile.id.clone();
        self.pick_save_path(
            owner,
            suggested,
            "Millivolt profiles (*.json)",
            cx,
            move |this, path, cx| this.export_result(this.core.export_profile(&id, &path), cx),
        );
    }

    pub(crate) fn export_result(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        match result {
            Ok(message) => self.show_notice(message, cx),
            Err(e) => self.toast_error = Some(e),
        }
        cx.notify();
    }

    /// Ask where to save a file, starting from `suggested`. The dialog lists only files with
    /// the same extension, adds it when the user leaves it out and asks before replacing a
    /// file. It runs on a thread of its own so this window keeps responding.
    pub(crate) fn pick_save_path(
        &mut self,
        owner: isize,
        suggested: std::path::PathBuf,
        type_name: &'static str,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut MainView, std::path::PathBuf, &mut Context<MainView>) + 'static,
    ) {
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let dir = suggested
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_default();
            let name = suggested
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let extension = suggested
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_else(|| "json".into());
            let _ = tx.send(millivolt_win32::file_dialog::save_file(
                owner,
                type_name,
                &format!("*.{extension}"),
                &extension,
                &dir,
                &name,
                "Save",
            ));
        });
        cx.spawn(async move |this, cx| {
            let Ok(picked) = rx.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Some(path)) => then(this, path, cx),
                Ok(None) => {}
                Err(e) => {
                    this.toast_error = Some(format!("Couldn't open the file picker. {e}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Add the profiles and favorites from an exported file. Nothing saved is replaced.
    pub(crate) fn import_profiles(&mut self, owner: isize, cx: &mut Context<Self>) {
        self.pick_json_file(
            owner,
            "Millivolt profiles (*.json)",
            "Import",
            cx,
            |this, path, cx| {
                this.background_action(
                    "preview-import",
                    cx,
                    move |core| core.preview_import(&path),
                    |this, preview, _| {
                        this.profile_import = Some(preview);
                    },
                );
            },
        );
    }

    /// Open a `.json` file the user picks (the dialog lists only `.json` files) and hand its
    /// path to `then`. The dialog runs on a thread of its own so this window keeps responding.
    pub(crate) fn pick_json_file(
        &mut self,
        owner: isize,
        type_name: &'static str,
        ok_label: &'static str,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut MainView, std::path::PathBuf, &mut Context<MainView>) + 'static,
    ) {
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(millivolt_win32::file_dialog::pick_file(
                owner, type_name, "*.json", ok_label,
            ));
        });
        cx.spawn(async move |this, cx| {
            let Ok(picked) = rx.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Some(path)) => then(this, path, cx),
                Ok(None) => {}
                Err(e) => {
                    this.toast_error = Some(format!("Couldn't open the file picker. {e}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// What a waiting import adds and skips, shown beside **Confirm import** until the user
    /// confirms or cancels it.
    pub(crate) fn import_preview_note(&self) -> Option<Div> {
        self.profile_import.as_ref().map(|preview| {
            div()
                .text_size(px(12.5))
                .text_color(c(text()))
                .child(SharedString::from(preview.summary.clone()))
        })
    }

    /// The Custom profiles version of [`Self::import_preview_note`]: the new profiles show
    /// faded in the list, so the text only points at them and adds what they can't show.
    fn import_preview_with_profiles(&self) -> Option<Div> {
        let preview = self.profile_import.as_ref()?;
        if preview.incoming.is_empty() {
            return self.import_preview_note();
        }
        let n = preview.incoming.len();
        let mut lead = if n == 1 {
            "1 new profile, shown faded below.".to_string()
        } else {
            format!("{n} new profiles, shown faded below.")
        };
        lead.push_str(" Nothing is saved until you choose Confirm import.");
        if preview.incoming.iter().any(|p| p.renamed) {
            lead.push_str(" A name you already use gets \"(imported)\".");
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(px(12.5)).text_color(c(text())).child(lead))
                .when(!preview.notes.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(muted()))
                            .child(SharedString::from(preview.notes.clone())),
                    )
                }),
        )
    }

    /// **Import** and **Export** for the custom profiles and favorites. The Tuning and
    /// Auto-tune pages both offer them.
    pub(crate) fn profile_backup_buttons(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        if let Some(preview) = &self.profile_import {
            // A file with only what is already saved has nothing to confirm.
            let changes = preview.changes;
            return div()
                .flex()
                .items_center()
                .gap(px(6.))
                .when(changes, |d| {
                    d.child(button_sm(
                        "confirm-import",
                        "Confirm import",
                        Btn::Primary,
                        self.busy.is_none(),
                        cx.listener(|this, _, _, cx| {
                            if let Some(preview) = this.profile_import.take() {
                                this.background_action(
                                    "import",
                                    cx,
                                    move |core| core.confirm_import(preview),
                                    |this, message, cx| this.show_notice(message, cx),
                                );
                            }
                        }),
                    ))
                })
                .child(button_sm(
                    "cancel-import",
                    if changes { "Cancel" } else { "Close" },
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.profile_import = None;
                        cx.notify();
                    }),
                ));
        }
        let anything = !s.settings.custom_profiles.is_empty()
            || s.settings.favorite_profiles.iter().any(Option::is_some);
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(button_sm(
                "import-profiles",
                "Import",
                Btn::Secondary,
                self.busy.is_none(),
                cx.listener(|this, _, window, cx| {
                    this.import_profiles(crate::view::hwnd_of(window), cx)
                }),
            ))
            .child(button_sm(
                "export-profiles",
                "Export",
                Btn::Secondary,
                self.busy.is_none() && anything,
                cx.listener(|this, _, window, cx| {
                    this.export_profiles(crate::view::hwnd_of(window), cx)
                }),
            ))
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

    pub fn render_tuning(&mut self, compact: bool, cx: &mut Context<Self>) -> Div {
        if let Some(editor) = &self.focus_curve {
            return self.render_focus(editor, cx);
        }
        div()
            .flex()
            .flex_col()
            .child(page_header("Tuning"))
            .children(self.render_tuning_banners(cx))
            .child(self.render_status_card(compact, cx))
            .child({
                let presets = div()
                    .debug_selector(|| "preset-column".into())
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(self.render_goals(compact, cx))
                    .child(self.preset_options(cx))
                    .when(self.strength_open, |d| d.child(self.render_strength(cx)))
                    .child(self.render_apply_row(cx));
                let custom = div()
                    .debug_selector(|| "profile-column".into())
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(section_label("Custom profiles"))
                    .child(self.render_custom_profiles(cx));
                if self.split_profiles() {
                    div()
                        .flex()
                        .gap(px(if self.wide { 24. } else { 16. }))
                        .child(presets.w(gpui::relative(0.54)).flex_none())
                        .child(custom.flex_1())
                } else {
                    div().child(presets).child(custom)
                }
            })
            .child(self.focus_entry(cx))
            .children(self.render_track_record(cx))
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
        if let Some(notice) = self.render_driver_notice(cx) {
            out.push(div().mt(px(16.)).child(notice).into_any_element());
        }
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
        if let Some(daily) = svc
            .filter(|v| {
                v.daily_paused_by_reset
                    && !matches!(v.safety, SafetyState::SafeMode { .. })
                    // Not while another profile is being tried.
                    && !matches!(v.active_tuning, ActiveTuningState::SessionActive { .. })
            })
            .and_then(|v| v.daily_profile.as_ref())
        {
            let at_stock = svc.is_some_and(|v| matches!(v.active_tuning, ActiveTuningState::Stock));
            let title = resolve_profile_title(Some(&daily.id), s);
            let profile = daily.clone();
            let ready = self.busy.is_none() && s.service_connected && !s.bench.running;
            out.push(
                banner(AMBER)
                    .mt(px(16.))
                    .child(ico(icons::WARNING, 16.).text_color(c(AMBER)))
                    .child(banner_text(
                        "The graphics driver reset, so Undervolt is off",
                        crash_banner_text(&title, at_stock),
                        AMBER_TEXT,
                    ))
                    .child(button_sm(
                        "crash-improve",
                        "Improve stability",
                        Btn::Secondary,
                        ready,
                        cx.listener(move |this, _, _, cx| {
                            this.improve_stability(profile.clone(), cx)
                        }),
                    ))
                    .child(button_sm(
                        "crash-keep-stock",
                        if at_stock {
                            "Stay at Stock"
                        } else {
                            "Reset to Stock"
                        },
                        Btn::Warning,
                        ready,
                        cx.listener(|this, _, _, cx| {
                            this.run_action("crash-keep-stock", None, cx, |core| {
                                core.reset_to_stock(GpuSelector::Index(0))
                                    .map(|_| ())
                                    .map_err(|e| e.to_string())
                            });
                        }),
                    ))
                    .into_any_element(),
            );
        }
        out.extend(self.render_failed_everyday_banner(cx));
        // A Strong or Max everyday profile that hasn't passed a stress test yet.
        if let Some(daily) = self.stress_offer() {
            let id = daily.id.clone();
            let dismiss_id = daily.id.clone();
            out.push(
                banner(cyan())
                    .mt(px(16.))
                    .child(ico(icons::PULSE, 16.).text_color(c(cyan())))
                    .child(banner_text(
                        format!("Check {} with a stress test", daily.name),
                        "Strong undervolts can crash in some games. A 30-minute stress test \
                         runs it under heavy, changing and light loads and stops at the first \
                         sign of trouble.",
                        text_strong(),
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

    fn render_status_card(&self, compact: bool, cx: &mut Context<Self>) -> Div {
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
                .rounded(crate::theme::card_radius())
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
                        .text_color(c(text_strong()))
                        .child(title),
                )
                .when(!sub.is_empty(), |d| {
                    d.child(
                        div()
                            .mt(px(2.))
                            .text_size(px(12.))
                            .text_color(c(muted()))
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
            Some(
                ActiveTuningState::SessionActive { profile_id }
                | ActiveTuningState::DailyActive { profile_id },
            ) => {
                let daily = matches!(tuning, Some(ActiveTuningState::DailyActive { .. }));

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
                let title = resolve_profile_title(Some(profile_id), s);
                let detail = sub.join(" \u{b7} ");
                crate::trace::hero(
                    compact,
                    title,
                    detail,
                    true,
                    hero_curve(s, true),
                    self.hero_delta(profile_id),
                )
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
            Some(ActiveTuningState::Stock) if s.service_connected => crate::trace::hero(
                compact,
                "Stock".into(),
                String::new(),
                false,
                hero_curve(s, false),
                None,
            ),
            _ => crate::trace::hero(
                compact,
                "Unavailable".into(),
                "Waiting for the hardware service".into(),
                false,
                None,
                None,
            ),
        }
    }

    fn comparison_for(
        &self,
        goal: PresetGoal,
    ) -> Option<(&millivolt_shared::BenchSession, f64, f64)> {
        let p = find_preset(
            &self.snapshot.vetted_presets,
            &self.active_family(),
            goal,
            self.strength,
        )
        .and_then(preset_to_profile)?;
        let gpu = &self.snapshot.telemetry.as_ref()?.gpu.name;
        self.bench
            .sessions
            .iter()
            .filter(|s| self.compatible(s.context.as_ref()))
            .filter_map(|s| preset_change(s, &p, gpu).map(|(power, fps)| (s, power, fps)))
            .max_by_key(|(s, ..)| s.created_unix_s)
    }

    /// Measured FPS and GPU power change vs Stock for the currently active profile, matching the
    /// installed GPU and exact profile settings (most recent compatible measurement).
    fn hero_delta(&self, profile_id: &ProfileId) -> Option<crate::trace::HeroDelta> {
        let s = &self.snapshot;
        let gpu = s
            .telemetry
            .as_ref()
            .map(|t| t.gpu.name.as_str())
            .or_else(|| s.tuner_status.as_ref().and_then(|t| t.gpu_name.as_deref()))?;
        let profile = self.core.resolve_profile(profile_id)?;
        let fp = millivolt_shared::tuning_fingerprint(&profile);

        let runs = self
            .tune_history
            .iter()
            .filter(|rec| {
                self.compatible(rec.context.as_ref()) && rec.stock.fps > 0. && rec.stock.watts > 0.
            })
            .filter_map(|rec| {
                let found = rec
                    .results
                    .iter()
                    .find(|r| millivolt_shared::tuning_fingerprint(&r.profile) == fp)?;
                Some((
                    rec.created_unix_s,
                    "Auto-tune",
                    (found.measured.fps / rec.stock.fps - 1.) * 100.,
                    (found.measured.watts / rec.stock.watts - 1.) * 100.,
                ))
            });
        let tests = self
            .bench
            .sessions
            .iter()
            .filter(|s| self.compatible(s.context.as_ref()))
            .filter_map(|sess| {
                preset_change(sess, &profile, gpu)
                    .map(|(power, fps)| (sess.created_unix_s, "Benchmark", fps, power))
            });
        runs.chain(tests)
            .max_by_key(|r| r.0)
            .map(|(when, source, fps_pct, power_pct)| {
                let when_text = crate::benchmark::millivolt_bench_time(when);
                let source = match s.driver_version.as_deref().filter(|v| !v.is_empty()) {
                    Some(driver) => format!("{source} \u{b7} {when_text} \u{b7} {driver}"),
                    None => format!("{source} \u{b7} {when_text}"),
                };
                crate::trace::HeroDelta {
                    fps_pct,
                    power_pct,
                    source,
                }
            })
    }

    fn render_goals(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let cell = |text: String, width: f32, header: bool, measured: bool| {
            div()
                .w(px(width))
                .flex_none()
                .text_right()
                .text_size(px(if header { 12. } else { 14. }))
                .font_weight(if header {
                    FontWeight::NORMAL
                } else {
                    FontWeight::SEMIBOLD
                })
                .text_color(c(if measured {
                    0xaafee1
                } else if header {
                    muted()
                } else {
                    0xffffff
                }))
                .child(text)
        };
        let mut rows = div()
            .flex()
            .flex_col()
            .gap(px(if compact { 1. } else { 5. }))
            .mt(px(if compact { 12. } else { 20. }))
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .mb(px(if compact { 1. } else { 2. }))
                    .child(section_label("Choose a preset").mt(px(0.)).mb(px(0.)))
                    .child(
                        div()
                            .flex()
                            .pr(px(44.))
                            .child(cell("GPU power".into(), 88., true, false))
                            .child(cell("FPS".into(), 78., true, false)),
                    ),
            );
        let family = self.active_family();
        let (active_id, _) = applied_profile(&self.snapshot);
        let active_preset = active_id
            .as_ref()
            .and_then(|id| preset_for_id(&self.snapshot.vetted_presets, id.as_str()));
        let mut measured = false;
        for goal in GOALS {
            let selected = self.goal == Some(goal);
            let active_badge = active_preset
                .filter(|p| p.goal == goal && p.family == family)
                .map(|p| {
                    if p.risk == self.strength {
                        "In use".to_string()
                    } else {
                        format!("In use · {}", strength_name(p.risk))
                    }
                });
            let (title, body) = goal_copy(goal);
            let comparison = self.comparison_for(goal);
            let (power, fps) = if let Some((_, w, f)) = comparison {
                measured = true;
                (percent(w), percent(f))
            } else {
                let (w, f) = match goal {
                    PresetGoal::PowerCutSamePerf => ("Lower", "Similar"),
                    PresetGoal::DeepPowerCut => ("Lowest", "Lower"),
                    PresetGoal::PerfBoost => ("Varies", "Higher"),
                };
                (w.into(), f.into())
            };
            let accent = if selected { 0xadffdf } else { 0xffffff };
            let title_el = div()
                .h(px(22.))
                .line_height(crate::theme::cap_centered_line_height(14., 22.))
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(accent))
                .child(title);
            let heading = match active_badge {
                Some(label) => div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(title_el)
                    .child(badge(label, 0xafffe2)),
                None => title_el,
            };
            let summary = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(heading)
                .child(div().text_size(px(12.)).text_color(c(0xf5f5f5)).child(body));
            let radio = div()
                .ml(px(12.))
                .size(px(16.))
                .flex_none()
                .rounded_full()
                .border_1()
                .border_color(c(if selected { 0xafffe2 } else { 0xeeeeee }))
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |d| {
                    d.child(div().size(px(7.)).rounded_full().bg(c(0xafffe2)))
                });
            let row = div()
                .id(SharedString::from(format!("goal-{goal:?}")))
                .flex()
                .items_center()
                .px(px(15.))
                .relative()
                .overflow_hidden()
                .min_h(px(if compact { 68. } else { 84. }))
                .py(px(8.))
                .child(crate::alpine::landscape(match goal {
                    PresetGoal::DeepPowerCut => 0,
                    PresetGoal::PowerCutSamePerf => 1,
                    PresetGoal::PerfBoost => 2,
                }))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(12.))
                        .bg(ca(0x061516, 0.44)),
                )
                .tab_index(0)
                .focus_visible(crate::widgets::focus_ring)
                .rounded(crate::theme::goal_radius())
                .border_2()
                .border_color(white(0.))
                .cursor_pointer()
                .when(selected, |d| d.border_color(crate::theme::active_border()))
                .when(!selected, |d| d.hover(|h| h.border_color(c(0xeeeeee))))
                .child(
                    div()
                        .mr(px(12.))
                        .child(ico(goal_icon(goal), 17.).text_color(c(accent))),
                )
                .child(summary)
                .child(cell(power, 88., false, comparison.is_some()))
                .child(cell(fps, 78., false, comparison.is_some()))
                .child(radio)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.goal = toggle_goal_selection(this.goal, goal);
                    cx.notify();
                }));
            rows = rows.child(row);
        }
        let hint = if measured {
            "Words show goals. Percentages compare this strength with Stock in Cold Current."
        } else {
            "These are goals. Benchmark to compare with Stock."
        };
        rows.child(
            div()
                .mt(px(if compact { 2. } else { 9. }))
                .pt(px(if compact { 3. } else { 12. }))
                .border_t_1()
                .border_color(line())
                .text_size(px(12.))
                .text_color(c(muted()))
                .child(hint),
        )
    }

    fn preset_options(&self, cx: &mut Context<Self>) -> Div {
        let session = self
            .goal
            .and_then(|goal| self.comparison_for(goal))
            .map(|(s, ..)| s.id.clone());
        let profile = self
            .goal
            .and_then(|goal| {
                find_preset(
                    &self.snapshot.vetted_presets,
                    &self.active_family(),
                    goal,
                    self.strength,
                )
            })
            .and_then(preset_to_profile);
        let risk = self.strength;
        let label = if session.is_some() {
            "View comparison"
        } else {
            "Benchmark"
        };
        let control = disclosure(
            "strength-open",
            "Strength",
            self.strength_open,
            cx.listener(|this, _, _, cx| {
                this.strength_open = !this.strength_open;
                cx.notify();
            }),
        )
        .mt(px(0.))
        .mb(px(0.))
        .mx(px(0.))
        .child(
            div()
                .text_color(c(
                    if matches!(risk, PresetRiskTier::High | PresetRiskTier::VeryHigh) {
                        risk_copy(risk).0
                    } else {
                        cyan()
                    },
                ))
                .child(strength_name(risk)),
        );
        div()
            .flex()
            .items_center()
            .justify_between()
            .mt(px(10.))
            .mb(px(6.))
            .child(control)
            .child(button_sm(
                "compare-goal",
                label,
                Btn::Secondary,
                profile.is_some(),
                cx.listener(move |this, _, _, cx| {
                    this.switch_tab(crate::view::NavTab::Benchmark, cx);
                    this.bench.viewing = session.clone();
                    this.bench.chart_profile = 0;
                    if session.is_none()
                        && this.bench.selected.is_empty()
                        && !this.snapshot.bench.running
                        && this.snapshot.bench.paused.is_none()
                        && let Some(p) = &profile
                    {
                        this.bench.mode = millivolt_shared::BenchMode::Workload;
                        this.bench.selected = vec![p.id.clone()];
                    }
                }),
            ))
    }

    fn render_strength(&self, cx: &mut Context<Self>) -> Div {
        let family = self.active_family();
        let preset = self.goal.and_then(|goal| {
            find_preset(&self.snapshot.vetted_presets, &family, goal, self.strength)
        });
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
                    .bg(white(0.11)),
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
            let starred = self
                .goal
                .and_then(|goal| find_preset(&self.snapshot.vetted_presets, &family, goal, tier))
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
                            .bg(c(text_strong()))
                            .shadow_md()
                    })
                    .when(!current, |d| {
                        d.top(px(6.))
                            .ml(px(-8.))
                            .size(px(16.))
                            .border_2()
                            .border_color(if done { c(risk_color) } else { line_strong() })
                            .bg(if done {
                                c(risk_color)
                            } else {
                                c(crate::theme::card())
                            })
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
                            .text_color(c(text_strong()))
                    })
                    .when(!current, |d| d.text_color(c(muted())))
                    .when(starred, |d| {
                        d.child(ico(icons::STAR_FILL, 10.).text_color(c(AMBER)))
                    })
                    .child(centered_text(strength_name(tier), 12., 20.))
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
            None if self.goal.is_none() => {
                vec!["Select a preset above to see its voltage, clock and memory limits.".into()]
            }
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
                    .text_color(c(text_soft()))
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
                    .text_color(c(muted()))
                    .children(specs),
            )
    }

    fn render_apply_row(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let svc = s.service_state.as_ref();
        let in_safe_mode = matches!(svc.map(|v| &v.safety), Some(SafetyState::SafeMode { .. }));
        let family = self.active_family();
        let preset = self
            .goal
            .and_then(|goal| find_preset(&s.vetted_presets, &family, goal, self.strength));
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
        let daily_done = is_current && active_daily;
        let p_try = profile.clone();
        let try_label = if applying {
            "Applying..."
        } else if is_current {
            "Stress test"
        } else {
            "Try until reboot"
        };
        let actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_wrap()
            .child(button(
                "apply-try",
                try_label,
                if self.goal.is_some() {
                    Btn::Primary
                } else {
                    Btn::Secondary
                },
                can_apply && !s.bench.running,
                cx.listener(move |this, _, _, cx| {
                    if let Some(p) = p_try.clone() {
                        if is_current {
                            this.open_stress_for(p.id, cx);
                        } else {
                            this.apply(p, ApplyMode::Session, cx);
                        }
                    }
                }),
            ))
            .child(button(
                "apply-daily",
                if daily_done {
                    "Stop using every day"
                } else {
                    "Use every day"
                },
                Btn::Secondary,
                can_apply && !s.bench.running,
                cx.listener(move |this, _, _, cx| {
                    if daily_done {
                        this.apply(
                            millivolt_desktop_core::core::stock_profile(),
                            ApplyMode::Daily,
                            cx,
                        );
                    } else if let Some(p) = profile.clone() {
                        this.apply(p, ApplyMode::Daily, cx);
                    }
                }),
            ))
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
                        let id = id.clone();
                        this.edit_settings(cx, move |core| core.toggle_favorite(&id));
                    }
                }),
            ));
        div()
            .mt(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(self.goal.is_some(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(muted()))
                        .child("Classic preset"),
                )
            })
            .child(actions)
            .when_some(note, |d, note| {
                d.child(div().text_size(px(12.)).text_color(c(muted())).child(note))
            })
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected_family = Some(pick.clone());
                    this.family_menu_open = false;
                    cx.notify();
                })),
            );
        }
        let picker = dropdown(
            select_trigger(
                "family-picker",
                short_family_label(&active_family).to_string(),
                open,
            )
            // Mouse-down (not click) so it pairs with the menu's click-outside close.
            .on_click(cx.listener(move |this, _, _, cx| {
                this.family_menu_open = !open;
                cx.notify();
            })),
            open,
            menu,
        );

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
        // Adaptive profiles fit only the curve they were made from, so say so before replacing it.
        let tied = s.reference_curve.as_ref().map_or(0, |r| {
            s.settings
                .custom_profiles
                .iter()
                .filter(|p| {
                    matches!(p.curve, CurveSpec::AdaptiveV1 { .. })
                        && millivolt_shared::adaptive::made_from(r, p)
                })
                .count()
        });
        let can_capture = is_stock && s.service_connected && self.busy.is_none();
        let confirming = self.confirm_capture && tied > 0 && can_capture;
        let ref_sub = if confirming {
            capture_warning(tied)
        } else {
            ref_sub
        };
        grouped(vec![
            row("Card family", None, picker).into_any_element(),
            row(
                "Stock reference",
                Some(ref_sub.into()),
                div()
                    .flex()
                    .gap(px(6.))
                    .when(confirming, |d| {
                        d.child(button_sm(
                            "capture-ref-cancel",
                            "Cancel",
                            Btn::Secondary,
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.confirm_capture = false;
                                cx.notify();
                            }),
                        ))
                    })
                    .child(button_sm(
                        "capture-ref",
                        if capturing {
                            "Capturing…"
                        } else if confirming {
                            "Capture anyway"
                        } else {
                            "Capture"
                        },
                        if confirming {
                            Btn::Warning
                        } else {
                            Btn::Secondary
                        },
                        can_capture,
                        cx.listener(move |this, _, _, cx| {
                            if tied > 0 && !confirming {
                                this.confirm_capture = true;
                                cx.notify();
                                return;
                            }
                            this.confirm_capture = false;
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
                    )),
            )
            .into_any_element(),
        ])
    }

    /// Your own and Auto-tuned profiles, always visible, with backup and **New profile**.
    fn split_profiles(&self) -> bool {
        self.split_tuning
    }

    fn render_custom_profiles(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let svc = s.service_state.as_ref();
        let new_form = self.custom_form.as_ref().filter(|f| f.editing.is_none());
        let new_open = new_form.is_some();
        let saved = s.settings.custom_profiles.len();
        // The count and how the list looks on the left, what to do with profiles on the right.
        let count = match saved {
            0 => "No saved profiles yet".to_owned(),
            1 => "1 saved profile".to_owned(),
            n => format!("{n} saved profiles"),
        };
        let toolbar = div()
            .flex()
            .when(self.split_profiles(), |d| d.flex_col())
            .items_center()
            .gap(px(12.))
            .min_h(px(46.))
            .px(px(14.))
            .py(px(10.))
            .child(
                div()
                    .when(!self.split_profiles(), |d| d.flex_1())
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().text_size(px(13.)).text_color(c(text())).child(count))
                    .when(saved > 0, |d| d.child(self.profiles_view_toggle(cx))),
            )
            .child(self.profile_backup_buttons(cx).child(button_sm_with_icon(
                "new-custom",
                icons::PLUS,
                "New profile",
                Btn::Secondary,
                // Greyed out while the blank form is open right under it (its own
                // Cancel closes it). While a profile is being edited it switches to a
                // blank form.
                !new_open,
                cx.listener(|this, _, _, cx| this.open_custom_form(None, cx)),
            )))
            .into_any_element();
        let mut rows = Vec::new();
        if let Some(note) = self.import_preview_with_profiles() {
            rows.push(note.px(px(14.)).py(px(10.)).into_any_element());
        }
        if let Some(form) = new_form {
            rows.push(self.revealed_custom_form(form, cx).into_any_element());
        }

        let (active_id, active_daily) = applied_profile(s);
        let in_safe_mode = matches!(svc.map(|v| &v.safety), Some(SafetyState::SafeMode { .. }));
        let can_apply =
            self.busy.is_none() && s.service_connected && !in_safe_mode && !s.bench.running;
        let cards_view = s.settings.profiles_view == CollectionView::Cards;
        let mut cards: Vec<AnyElement> = Vec::new();
        // The edit form and the index of the card it edits.
        let mut card_form: Option<(usize, AnyElement)> = None;
        for (idx, profile) in s.settings.custom_profiles.iter().enumerate() {
            let is_active = active_id.as_ref() == Some(&profile.id)
                && s.service_state
                    .as_ref()
                    .and_then(|state| state.applied_profile())
                    .is_some_and(|active| active.same_tuning(profile));
            let (p_try, p_daily, p_edit) = (profile.clone(), profile.clone(), profile.clone());
            let p_export = profile.clone();
            let (p_try_now, p_daily_now) = (profile.clone(), profile.clone());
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
                .child(if self.needs_rebuild(profile) && !is_active {
                    let id = profile.id.clone();
                    button_sm(
                        ("c-rebuild", idx),
                        "Rebuild",
                        Btn::Primary,
                        self.busy.is_none() && s.service_connected && !s.bench.running,
                        cx.listener(move |this, _, _, cx| {
                            let id = id.clone();
                            this.run_action(
                                "rebuild",
                                Some(
                                    "Profile rebuilt. Run a stress test before using it every day",
                                ),
                                cx,
                                move |core| core.rebuild_profile(&id),
                            );
                        }),
                    )
                    .into_any_element()
                } else if is_active && active_daily {
                    // Everyday profile is active: one click switches it to Try (until reboot).
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        // A card shows this in its heading already.
                        .when(!cards_view, |d| {
                            d.child(badge("In use · every day", mint()))
                        })
                        .child(button_sm(
                            ("c-try-now", idx),
                            "Try",
                            Btn::Secondary,
                            can_apply,
                            cx.listener(move |this, _, _, cx| {
                                this.switch_daily_to_try(p_try_now.clone(), cx)
                            }),
                        ))
                        .into_any_element()
                } else if is_active {
                    // Trying it now: one click makes it the everyday profile.
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(!cards_view, |d| {
                            d.child(badge("In use · until reboot", mint()))
                        })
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
                .when(matches!(profile.curve, CurveSpec::AdaptiveV1 { .. }), |d| {
                    let source = profile.clone();
                    d.child(button_sm(
                        ("focus-copy", idx),
                        "Focus",
                        Btn::Secondary,
                        self.busy.is_none() && s.service_connected && !s.bench.running,
                        cx.listener(move |this, _, _, cx| {
                            this.open_focus(
                                focus::FocusSource::Copy(source.clone()),
                                format!("{} copy", source.name),
                                cx,
                            );
                        }),
                    ))
                })
                .when(cards_view, |d| {
                    let source = profile.clone();
                    d.child(button_sm(
                        ("c-improve", idx),
                        "Improve stability",
                        Btn::Secondary,
                        self.busy.is_none() && s.service_connected && !s.bench.running,
                        cx.listener(move |this, _, _, cx| {
                            this.improve_stability(source.clone(), cx)
                        }),
                    ))
                });
            // Favorite, export, edit and delete: beside the name on a card, at the end of a row.
            let tools = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .child(star_button_md(
                    ("c-star", idx),
                    starred,
                    starred || !favorites_full,
                    cx.listener(move |this, _, _, cx| {
                        let star_id = star_id.clone();
                        this.edit_settings(cx, move |core| core.toggle_favorite(&star_id));
                    }),
                ))
                .child(icon_button_md(
                    ("c-export", idx),
                    icons::EXPORT,
                    self.busy.is_none(),
                    cx.listener(move |this, _, window, cx| {
                        this.export_one_profile(crate::view::hwnd_of(window), &p_export, cx)
                    }),
                ))
                .child(
                    // The pencil toggles this profile's edit form (tinted while it is open).
                    icon_button_md(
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
                    .when(editing_this, |d| d.bg(ca(cyan(), 0.16))),
                )
                .child(icon_button_md(
                    ("c-delete", idx),
                    icons::TRASH,
                    !is_active,
                    cx.listener(move |this, _, _, cx| {
                        this.request_delete(
                            crate::view::DeleteItem::Profile(delete_id.clone()),
                            cx,
                        );
                    }),
                ));
            let (control, card_tools) = if cards_view {
                (control, Some(tools))
            } else {
                (control.child(tools.ml_auto()), None)
            };
            let tag = self.profile_tag(profile);
            let subtitle = profile_subtitle(profile);
            let sub = (!subtitle.is_empty()).then(|| SharedString::from(subtitle));
            if cards_view {
                let evidence = self.profile_evidence(profile);
                let delta = self.hero_delta(&profile.id);
                let drop_id = profile.id.clone();
                let grip = (saved > 1).then(|| reorder_grip(profile).into_any_element());
                cards.push(
                    profile_card(
                        profile,
                        grip,
                        is_active.then_some((
                            if active_daily {
                                "In use · every day"
                            } else {
                                "In use · until reboot"
                            },
                            mint(),
                        )),
                        tag,
                        delta,
                        evidence,
                        card_tools.unwrap_or_else(div),
                        control,
                    )
                    .when(is_active, |d| d.border_color(ca(cyan(), 0.45)))
                    .when(editing_this, |d| d.border_color(ca(cyan(), 0.7)))
                    .when(saved > 1, |d| {
                        d.drag_over::<DraggedProfile>(|style, _, _, _| {
                            style.bg(ca(cyan(), 0.08)).border_color(ca(cyan(), 0.45))
                        })
                        .on_drop(cx.listener(
                            move |this, dragged: &DraggedProfile, _, cx| {
                                let source = dragged.0.clone();
                                let drop_id = drop_id.clone();
                                this.edit_settings(cx, move |core| {
                                    core.reorder_custom_profile(&source, &drop_id)
                                });
                            },
                        ))
                    })
                    .into_any_element(),
                );
                if editing_this && let Some(form) = self.custom_form.as_ref() {
                    card_form = Some((
                        cards.len() - 1,
                        self.revealed_custom_form(form, cx).into_any_element(),
                    ));
                }
                continue;
            }
            let row_el: AnyElement = if saved > 1 || self.split_profiles() {
                let drop_id = profile.id.clone();
                let heading = match tag {
                    Some((label, color)) => div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            centered_text(profile.name.clone(), 13., 22.)
                                .text_size(px(13.))
                                .text_color(c(text())),
                        )
                        .child(badge(label, color)),
                    None => div()
                        .text_size(px(13.))
                        .text_color(c(text()))
                        .child(profile.name.clone()),
                };
                div()
                    .id(SharedString::from(format!(
                        "custom-row-{}",
                        profile.id.as_str()
                    )))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .min_h(px(46.))
                    .pl(px(8.))
                    .pr(px(14.))
                    .py(px(10.))
                    .drag_over::<DraggedProfile>(|style, _, _, _| style.bg(ca(cyan(), 0.08)))
                    .on_drop(cx.listener(move |this, dragged: &DraggedProfile, _, cx| {
                        let source = dragged.0.clone();
                        let drop_id = drop_id.clone();
                        this.edit_settings(cx, move |core| {
                            core.reorder_custom_profile(&source, &drop_id)
                        });
                    }))
                    .when(saved > 1, |d| d.child(reorder_grip(profile)))
                    .when(self.split_profiles(), |d| d.flex_wrap())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(heading)
                            .when_some(sub, |d, s| {
                                d.child(
                                    div()
                                        .mt(px(1.))
                                        .text_size(px(11.5))
                                        .text_color(c(muted()))
                                        .child(s),
                                )
                            }),
                    )
                    .child(control.when(self.split_profiles(), |d| d.w_full().flex_wrap()))
                    .into_any_element()
            } else {
                row_with_badge(profile.name.clone(), tag, sub, control).into_any_element()
            };
            rows.push(row_el);
            if let Some(form) = self
                .custom_form
                .as_ref()
                .filter(|f| f.editing.as_ref() == Some(&profile.id))
            {
                rows.push(self.revealed_custom_form(form, cx).into_any_element());
            }
        }
        // An import waiting for **Confirm import**: its profiles, faded, after the saved ones.
        for incoming in self.profile_import.iter().flat_map(|p| &p.incoming) {
            let profile = &incoming.profile;
            let tag = self.profile_tag(profile);
            let when = if incoming.favorite {
                "Saved as a favorite when you confirm"
            } else {
                "Saved when you confirm"
            };
            if cards_view {
                cards.push(
                    profile_card(
                        profile,
                        None,
                        Some(("New", mint())),
                        tag,
                        self.hero_delta(&profile.id),
                        None,
                        div(),
                        div().child(
                            centered_text(when, 12., 26.)
                                .text_size(px(12.))
                                .text_color(c(faint())),
                        ),
                    )
                    .opacity(0.6)
                    .border_dashed()
                    .border_color(ca(mint(), 0.55))
                    .into_any_element(),
                );
            } else {
                let subtitle = profile_subtitle(profile);
                rows.push(
                    row_with_badge(
                        profile.name.clone(),
                        tag,
                        (!subtitle.is_empty()).then(|| SharedString::from(subtitle)),
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(badge("New", mint()))
                            .child(
                                centered_text(when, 12., 26.)
                                    .text_size(px(12.))
                                    .text_color(c(faint())),
                            ),
                    )
                    .opacity(0.6)
                    // Saved rows start after a drag handle when there are two or more.
                    .when(saved > 1, |d| d.pl(px(36.)))
                    .into_any_element(),
                );
            }
        }
        if saved == 0 && cards.is_empty() {
            rows.insert(0, toolbar);
            return grouped(rows);
        }
        // Keep the toolbar and the page below the collection stationary in both views.
        let collection = |body: Div| {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(grouped(vec![toolbar]))
                .child(
                    div()
                        .id("saved-profiles")
                        .h(px(302.))
                        .flex_none()
                        .overflow_y_scroll()
                        .track_scroll(&self.profile_scroll)
                        .child(body),
                )
        };
        if !cards_view || cards.is_empty() {
            return collection(grouped(rows));
        }
        // The edit form opens right below the row of the card it edits, across the whole grid.
        let columns = if self.narrow || self.split_profiles() {
            1
        } else {
            2
        };
        if let Some((index, form)) = card_form {
            let at = ((index / columns + 1) * columns).min(cards.len());
            cards.insert(
                at,
                grouped(vec![form])
                    .col_span_full()
                    .border_color(ca(cyan(), 0.7))
                    .into_any_element(),
            );
        }
        collection(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .when(!rows.is_empty(), |d| d.child(grouped(rows)))
                .child(
                    div()
                        .grid()
                        .grid_cols(columns as u16)
                        .gap(px(10.))
                        .children(cards),
                ),
        )
    }

    /// **Cards** or **List** beside the Custom profiles buttons.
    fn profiles_view_toggle(&self, cx: &mut Context<Self>) -> Div {
        let view = cx.entity().downgrade();
        segmented_sm(
            "profiles-view",
            &[
                (CollectionView::Cards, "Cards".into()),
                (CollectionView::List, "List".into()),
            ],
            self.snapshot.settings.profiles_view,
            true,
            move |v, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.profile_scroll.set_offset(gpui::point(px(0.), px(0.)));
                    this.edit_settings(cx, move |core| core.set_profiles_view(v));
                });
            },
        )
    }

    /// What is known about a saved profile's stability on this PC.
    fn profile_evidence(&self, profile: &TuningProfile) -> Option<(&'static str, u32)> {
        use millivolt_shared::StressStatus;
        if self.needs_rebuild(profile) {
            return Some(("Made from another Stock curve", AMBER));
        }
        let evidence = self.stress_evidence(profile);
        // A pass that came with an imported file, unless a newer test here says otherwise.
        if evidence.is_some_and(|e| e.imported && e.passed) {
            return Some(("Stress test passed", mint()));
        }
        let latest = self
            .stress
            .records
            .iter()
            .filter(|r| {
                self.compatible(r.context.as_ref())
                    && millivolt_desktop_core::core::same_settings(&r.profile, profile)
                    && matches!(r.status, StressStatus::Passed | StressStatus::Failed { .. })
            })
            .max_by_key(|r| r.created_unix_s);
        if let Some(r) = latest {
            if matches!(r.status, StressStatus::Failed { .. }) {
                return Some(("Stress test failed", AMBER));
            }
            if matches!(r.minutes, 10 | 30 | 60)
                && r.elapsed_s == r.minutes * 60
                && r.checks_passed > 0
            {
                return Some(("Stress test passed", mint()));
            }
        }
        if self
            .snapshot
            .settings
            .imported_settings
            .contains(&millivolt_shared::tuning_fingerprint(profile))
            && !evidence.is_some_and(|e| e.passed)
        {
            Some(("Imported \u{b7} run a stress test here", AMBER))
        } else if self.tune_history.iter().any(|r| {
            self.compatible(r.context.as_ref())
                && r.results.iter().any(|result| {
                    millivolt_desktop_core::core::same_settings(&result.profile, profile)
                })
        }) {
            Some(("Auto-tune verified", mint()))
        } else {
            Some(("Needs a stress test", faint()))
        }
    }

    /// The newest completed stress test of these settings on this card, with any driver, also
    /// one that came with an imported file.
    fn stress_evidence(
        &self,
        profile: &TuningProfile,
    ) -> Option<millivolt_desktop_core::core::StressEvidence> {
        let card = self
            .snapshot
            .measurement_context
            .as_ref()?
            .gpu_hash
            .as_ref()?;
        millivolt_desktop_core::core::stress_evidence(
            &self.stress.records,
            &self.snapshot.settings.imported_passes,
            profile,
            card,
        )
    }

    /// An adaptive profile made from another Stock curve than the one saved now.
    fn needs_rebuild(&self, profile: &TuningProfile) -> bool {
        needs_rebuild(self.snapshot.reference_curve.as_ref(), profile)
    }

    fn compatible(&self, context: Option<&millivolt_shared::MeasurementContext>) -> bool {
        context.is_some_and(|c| {
            c.gpu_hash.is_some()
                && c.driver.is_some()
                && Some(c) == self.snapshot.measurement_context.as_ref()
        })
    }

    fn profile_tag(&self, profile: &TuningProfile) -> Option<(&'static str, u32)> {
        self.tune_history
            .iter()
            .any(|run| {
                run.results.iter().any(|result| {
                    millivolt_desktop_core::core::same_settings(&result.profile, profile)
                })
            })
            .then(|| ("Auto-tune", cyan()))
    }

    /// Open **Improve stability** for `profile` on the Auto-tune page.
    pub(crate) fn improve_stability(&mut self, profile: TuningProfile, cx: &mut Context<Self>) {
        // Switching tabs clears any open confirmation, so open the screen afterwards.
        self.switch_tab(NavTab::AutoTune, cx);
        if matches!(
            self.core.auto_tune_state(),
            millivolt_desktop_core::core::AutoTuneState::Idle
        ) {
            self.tune_confirm = Some(crate::auto_tune::Confirm::Improve(profile));
        } else {
            self.show_notice("Finish or dismiss the current search first.", cx);
        }
        cx.notify();
    }

    /// [`Self::render_custom_form`], scrolled into view when it has just opened. The page moves
    /// only as far as the form's bottom edge, and never past its top, so the card or row it
    /// edits stays in sight when there is room.
    fn revealed_custom_form(&self, form: &CustomForm, cx: &mut Context<Self>) -> Div {
        let reveal = form.reveal.clone();
        let split = self.split_profiles();
        let form_is_new = form.editing.is_none();
        let handle = if self.snapshot.settings.custom_profiles.is_empty() {
            self.scroll_handles[self.tab as usize].clone()
        } else {
            self.profile_scroll.clone()
        };
        div()
            .on_children_prepainted(move |bounds, window, _| {
                let tries = reveal.replace(0);
                if tries == 0 || (split && form_is_new) {
                    return;
                }
                let Some(form) = bounds.first() else {
                    return;
                };
                let view = handle.bounds();
                let margin = px(16.);
                let below = form.bottom() + margin - view.bottom();
                let room = (form.top() - view.top() - margin).max(px(0.));
                let shift = below.min(room);
                if shift <= px(0.) {
                    return;
                }
                let mut offset = handle.offset();
                let floor = -handle.max_offset().y;
                let wanted = offset.y - shift;
                offset.y = wanted.max(floor);
                // The page may not have grown by the form's height yet: try again next frame.
                if wanted < floor {
                    reveal.set(tries - 1);
                }
                handle.set_offset(offset);
                // A refresh is ignored while the window draws, so ask for the next frame instead.
                window.on_next_frame(|window, _| window.refresh());
            })
            .child(self.render_custom_form(form, cx))
    }

    fn render_custom_form(&self, form: &CustomForm, cx: &mut Context<Self>) -> Div {
        let saved = form
            .editing
            .as_ref()
            .and_then(|id| {
                self.snapshot
                    .settings
                    .custom_profiles
                    .iter()
                    .find(|p| &p.id == id)
            })
            .cloned();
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
                            .child(div().text_color(c(muted())).child(label))
                            .children(hint.map(|h| div().text_color(c(faint())).child(h))),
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
                            .text_color(c(muted()))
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
            .when_some(saved, |d, profile| {
                let history = self.core.profile_history(&profile.id);
                let last = history.len().saturating_sub(1);
                let mut actions = div().flex().flex_wrap().items_center().gap(px(8.));
                if last > 0 {
                    actions = actions.child(button_sm(
                        "revision-history",
                        if form.history_open {
                            "Hide history"
                        } else {
                            "History"
                        },
                        Btn::Secondary,
                        true,
                        cx.listener(|this, _, _, cx| {
                            if let Some(form) = this.custom_form.as_mut() {
                                form.history_open = !form.history_open;
                            }
                            cx.notify();
                        }),
                    ));
                }
                let profile_for_improve = profile.clone();
                let mut d = d.child(actions.child(button_sm(
                    "improve-custom",
                    "Improve stability",
                    Btn::Secondary,
                    !self.core.bench_running()
                        && matches!(
                            self.core.auto_tune_state(),
                            millivolt_desktop_core::core::AutoTuneState::Idle
                        ),
                    cx.listener(move |this, _, _, cx| {
                        this.improve_stability(profile_for_improve.clone(), cx);
                    }),
                )));
                if last > 0 && form.history_open {
                    let mut list = div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .pl(px(10.))
                        .border_l_1()
                        .border_color(line())
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(c(text_soft()))
                                .child(format!("Current \u{b7} {}", profile_settings(&profile))),
                        );
                    for (index, prior) in history[..last].iter().enumerate().rev() {
                        let prior = prior.clone();
                        let settings = profile_settings(&prior);
                        let label = match self.profile_evidence(&prior) {
                            Some((evidence, _)) => {
                                format!(
                                    "Revision {} \u{b7} {settings} \u{b7} {evidence}",
                                    index + 1
                                )
                            }
                            None => format!("Revision {} \u{b7} {settings}", index + 1),
                        };
                        list = list.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.))
                                .child(div().text_size(px(12.)).text_color(c(muted())).child(label))
                                .child(button_sm(
                                    ("restore-revision", index),
                                    "Restore as copy",
                                    Btn::Secondary,
                                    true,
                                    cx.listener(move |this, _, _, cx| {
                                        let prior = prior.clone();
                                        this.edit_settings(cx, move |core| {
                                            core.restore_revision_copy(&prior)
                                        });
                                    }),
                                )),
                        );
                    }
                    d = d.child(list);
                }
                d
            })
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
                            .text_color(c(faint()))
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

/// A saved profile as a card. `status` is a second badge after the tag ("In use", or "New" for
/// a profile an import would add); the caller marks the active card's border.
/// The handle a saved profile is dragged by to reorder it, in a list row or on a card.
fn reorder_grip(profile: &TuningProfile) -> gpui::Stateful<Div> {
    let drag_id = profile.id.clone();
    let title: SharedString = profile.name.clone().into();
    div()
        .id(SharedString::from(format!(
            "custom-handle-{}",
            profile.id.as_str()
        )))
        .flex_none()
        .p(px(3.))
        .rounded(px(5.))
        .text_color(c(faint()))
        .cursor(REORDER_CURSOR)
        .group(ICO_HOST)
        .hover(|s| s.bg(white(0.05)))
        .child(ico_hover(icons::GRIP, 13., faint(), c(text_soft())))
        .on_drag(DraggedProfile(drag_id), move |_, offset, _, cx| {
            cx.new(|_| DragGhost {
                title: title.clone(),
                offset,
            })
        })
}

#[allow(clippy::too_many_arguments)]
fn profile_card(
    profile: &TuningProfile,
    grip: Option<AnyElement>,
    status: Option<(&'static str, u32)>,
    tag: Option<(&'static str, u32)>,
    delta: Option<crate::trace::HeroDelta>,
    evidence: Option<(&'static str, u32)>,
    tools: Div,
    actions: Div,
) -> gpui::Stateful<Div> {
    let specs = spec_cells(profile).into_iter().map(|(label, value)| {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(div().text_size(px(11.)).text_color(c(faint())).child(label))
            .child(div().text_size(px(14.)).text_color(c(text())).child(value))
    });
    div()
        .id(SharedString::from(format!(
            "custom-card-{}",
            profile.id.as_str()
        )))
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(14.))
        .min_w_0()
        .rounded(px(13.))
        .bg(crate::widgets::card_bg())
        .border_1()
        .border_color(line())
        // Every card has the same lines (name, tags, settings, vs Stock, evidence, actions), so
        // cards side by side line up whatever their tags say.
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    // With two or more saved profiles a grip before the name drags the card. The
                    // favorite, export, edit and delete buttons sit at the right of the name, and
                    // the negative margins keep their padding from making the line taller.
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when_some(grip, |d, grip| d.child(grip).ml(px(-5.)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(text_strong()))
                                .child(profile.name.clone()),
                        )
                        .child(tools.my(px(-4.)).mr(px(-6.))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(match tag {
                            Some((label, color)) => badge(label, color),
                            None => badge("Custom", crate::theme::SLATE),
                        })
                        .when_some(status, |d, (label, color)| d.child(badge(label, color))),
                ),
        )
        .child(div().flex().gap(px(10.)).children(specs))
        // Measured against Stock (Auto-tune or a Cold Current benchmark), on every card.
        .child(match delta {
            Some(delta) => crate::trace::delta_badges(delta),
            None => div().child(
                centered_text("Not compared with Stock yet", 12., 22.)
                    .text_size(px(12.))
                    .text_color(c(faint())),
            ),
        })
        .when_some(evidence, |d, (label, color)| {
            d.child(div().text_size(px(12.)).text_color(c(color)).child(label))
        })
        // In a grid row the shorter card's actions stay level with its neighbour's.
        .child(actions.flex_wrap().mt_auto())
}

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

/// The banner after a driver reset under the everyday profile `title`.
fn crash_banner_text(title: &str, at_stock: bool) -> String {
    let card = if at_stock {
        "Your card is back at Stock."
    } else {
        "Millivolt couldn't confirm that your card is back at Stock."
    };
    format!(
        "{title} was in use when it happened. {card} The profile stays saved: turn Undervolt on \
         to use it again, or make it more stable first."
    )
}

/// Shown before a new capture replaces the Stock curve `tied` adaptive profiles were made from.
fn capture_warning(tied: usize) -> String {
    if tied == 1 {
        "1 adaptive profile was made from the saved curve. After a new capture, rebuild it and \
         run a stress test again."
            .into()
    } else {
        format!(
            "{tied} adaptive profiles were made from the saved curve. After a new capture, \
             rebuild each one and run a stress test again."
        )
    }
}

fn needs_rebuild(
    reference: Option<&millivolt_shared::ReferenceCurveDocument>,
    profile: &TuningProfile,
) -> bool {
    reference.is_some_and(|r| !millivolt_shared::adaptive::made_from(r, profile))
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
    if daily == Some(id) {
        return Some(ApplyMode::Daily);
    }
    match active {
        Some(ActiveTuningState::DailyActive { profile_id }) if profile_id == id => {
            Some(ApplyMode::Daily)
        }
        Some(ActiveTuningState::SessionActive { profile_id }) if profile_id == id => {
            Some(ApplyMode::Session)
        }
        _ => None,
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
            CurveSpec::AdaptiveV1 {
                max_mv, mhz_at_max, ..
            } => (max_mv.to_string(), mhz_at_max.to_string()),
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
        PresetGoal::PowerCutSamePerf => include_bytes!("../icons/ui/balance.svg"),
        PresetGoal::DeepPowerCut => icons::LEAF,
        PresetGoal::PerfBoost => include_bytes!("../icons/ui/rising.svg"),
    }
}

// ---------------------------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------------------------

fn preset_change(
    s: &millivolt_shared::BenchSession,
    p: &TuningProfile,
    gpu: &str,
) -> Option<(f64, f64)> {
    use millivolt_shared::{BenchMode, SessionKind, SessionStatus, WorkloadScene};
    if gpu.trim().is_empty()
        || s.gpu_name.as_deref() != Some(gpu)
        || s.kind != SessionKind::Queue
        || s.status != SessionStatus::Completed
        || s.definition.mode != BenchMode::Workload
        || !matches!(
            s.definition.scene,
            WorkloadScene::ColdCurrent | WorkloadScene::ColdCurrentVisible
        )
    {
        return None;
    }
    let summary = |r: &millivolt_shared::ProfileResult| {
        r.unstable.is_none() && r.summary.as_ref().is_some_and(|m| m.runs > 0)
    };
    let stock = s
        .results
        .iter()
        .find(|r| r.profile.is_stock() && summary(r))?
        .summary
        .as_ref()?
        .mean
        .avg_gpu_w?;
    let result = s
        .results
        .iter()
        .find(|r| {
            summary(r)
                && r.profile.gpu == p.gpu
                && r.profile.curve == p.curve
                && r.profile.memory == p.memory
        })?
        .summary
        .as_ref()?;
    let w = result.mean.avg_gpu_w?;
    let fps = result.perf_vs_stock_pct?;
    let power = (w / stock - 1.) * 100.;
    (stock > 0. && w > 0. && stock.is_finite() && power.is_finite() && fps.is_finite())
        .then_some((power, fps))
}

fn percent(change: f64) -> String {
    if change.abs() < 0.05 {
        "0%".to_string()
    } else {
        format!("{change:+.1}%")
    }
}

pub fn strength_name(r: PresetRiskTier) -> &'static str {
    r.strength_label()
}

pub fn goal_copy(goal: PresetGoal) -> (&'static str, &'static str) {
    match goal {
        PresetGoal::PowerCutSamePerf => ("Balanced", "Aim for the same speed with less power."),
        PresetGoal::DeepPowerCut => ("Efficiency", "Save more power, trading a little speed."),
        PresetGoal::PerfBoost => ("Performance", "Aim for more frames per second."),
    }
}

/// Colour and plain-language risk explanation for a step.
pub fn risk_copy(risk: PresetRiskTier) -> (u32, &'static str) {
    match risk {
        PresetRiskTier::Low => (mint(), "Very safe. Works on nearly every card."),
        PresetRiskTier::Moderate => (mint(), "Safe on most cards. A good place to start."),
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

/// Build real Stock vs. active curve data for the Tuning hero when a matching Stock reference
/// curve is stored. Returns `None` before capture or if the stored curve belongs to another GPU.
fn hero_curve(s: &DesktopStateSnapshot, tuned: bool) -> Option<crate::trace::HeroCurve> {
    let reference = s.reference_curve.as_ref()?;
    let active_gpu = s
        .telemetry
        .as_ref()
        .map(|t| t.gpu.name.as_str())
        .or_else(|| s.tuner_status.as_ref().and_then(|t| t.gpu_name.as_deref()));
    if let (Some(ref_gpu), Some(gpu)) = (reference.gpu_name.as_deref(), active_gpu)
        && !ref_gpu.eq_ignore_ascii_case(gpu)
    {
        return None;
    }
    let mut stock: Vec<(u32, u32)> = reference.curve.iter().map(|p| (p.mv, p.mhz)).collect();
    stock.sort_unstable();
    stock.dedup_by_key(|p| p.0);
    if stock.len() < 2 {
        return None;
    }
    let active = if tuned {
        let mut pts: Vec<(u32, u32)> = s
            .tuner_status
            .as_ref()
            .map(|t| {
                t.tuning
                    .curve
                    .iter()
                    .filter_map(|p| p.mhz.map(|mhz| (p.mv, mhz)))
                    .collect()
            })
            .unwrap_or_default();
        pts.sort_unstable();
        pts.dedup_by_key(|p| p.0);
        if pts.len() >= 2 { pts } else { Vec::new() }
    } else {
        Vec::new()
    };
    let cap = if tuned {
        s.active_cap_mv.map(|mv| (mv, s.active_cap_mhz))
    } else {
        None
    };
    Some(crate::trace::HeroCurve {
        stock,
        active,
        cap,
        accent: if tuned { mint() } else { cyan() },
    })
}

/// Catalog entry for a profile id, if it is a vetted preset.
/// Voltage cap, core clock and memory for a profile card. Missing values read "Factory".
pub fn spec_cells(profile: &TuningProfile) -> [(&'static str, String); 3] {
    let (mv, mhz) = match &profile.curve {
        CurveSpec::AdaptiveV1 {
            max_mv, mhz_at_max, ..
        } => (Some(*max_mv), Some(*mhz_at_max)),
        CurveSpec::Custom { max_mv, mhz_at_max } => (Some(*max_mv), *mhz_at_max),
        CurveSpec::Stock | CurveSpec::Preset { .. } => (None, None),
    };
    let memory = match profile.memory {
        MemorySpec::Stock => "Stock".to_owned(),
        MemorySpec::OffsetMhz(n) => format!("{n:+} MHz"),
        MemorySpec::OffsetPct(p) => format!("{p:+.0} %"),
    };
    [
        (
            "Voltage cap",
            mv.map_or_else(|| "Factory".into(), |v| format!("{v} mV")),
        ),
        (
            "Core clock",
            mhz.map_or_else(|| "Factory".into(), |v| format!("{v} MHz")),
        ),
        ("Memory", memory),
    ]
}

pub fn preset_for_id<'a>(presets: &'a [VettedPresetDto], id: &str) -> Option<&'a VettedPresetDto> {
    presets.iter().find(|p| p.id == id)
}

/// Pick the vetted preset that should start selected on the Tuning page: only when a
/// built-in preset is actively applied (never at Stock or for a custom/Auto-tuned profile).
pub(crate) fn initial_preset_selection<'a>(
    state: Option<&ActiveTuningState>,
    presets: &'a [VettedPresetDto],
) -> Option<&'a VettedPresetDto> {
    let active_id = match state? {
        ActiveTuningState::SessionActive { profile_id }
        | ActiveTuningState::DailyActive { profile_id }
        | ActiveTuningState::ApplyMismatch { profile_id, .. } => profile_id,
        ActiveTuningState::Stock => return None,
    };
    preset_for_id(presets, active_id.as_str())
}

/// Clicking a preset goal selects it; clicking the already-selected goal de-selects it.
pub(crate) fn toggle_goal_selection(
    current: Option<PresetGoal>,
    clicked: PresetGoal,
) -> Option<PresetGoal> {
    if current == Some(clicked) {
        None
    } else {
        Some(clicked)
    }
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

/// Friendly name for a vetted preset, e.g. "Balanced · Standard".
pub fn human_preset_name(preset: &VettedPresetDto) -> String {
    format!(
        "{} · {}",
        goal_copy(preset.goal).0,
        strength_name(preset.risk)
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
    if let Some(active) = s
        .service_state
        .as_ref()
        .and_then(|state| state.applied_profile())
        .filter(|p| {
            &p.id == id
                && s.settings
                    .custom_profiles
                    .iter()
                    .any(|saved| &saved.id == id && !saved.same_tuning(p))
        })
    {
        return format!("{} (earlier settings)", active.name);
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

pub fn profile_subtitle(profile: &TuningProfile) -> String {
    let trimmed = profile.description.trim();
    if !trimmed.is_empty() {
        return trimmed.to_owned();
    }
    profile_settings(profile)
}

/// The settings alone ("850 mV cap @ 2700 MHz · +1000 MHz memory"), never the description.
pub fn profile_settings(profile: &TuningProfile) -> String {
    let mut parts = Vec::new();
    if let CurveSpec::AdaptiveV1 {
        max_mv, mhz_at_max, ..
    } = profile.curve
    {
        parts.push(format!("Adaptive {max_mv} mV @ {mhz_at_max} MHz"));
    }
    if let CurveSpec::Custom { max_mv, mhz_at_max } = profile.curve {
        let mut core = format!("{max_mv} mV cap");
        if let Some(m) = mhz_at_max {
            core.push_str(&format!(" @ {m} MHz"));
        }
        parts.push(core);
    }
    if let Some(mem) = format_memory_short(&profile.memory) {
        parts.push(mem);
    }
    parts.join(" · ")
}

fn format_memory_short(mem: &MemorySpec) -> Option<String> {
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
    free_profile_id(if slug.is_empty() { "custom" } else { slug }, taken)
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
    let mem_val = mem_val.trim().replace(',', ".").replace('\u{2212}', "-");
    let memory = match mem_mode {
        MemMode::Stock => MemorySpec::Stock,
        MemMode::OffsetMhz => MemorySpec::OffsetMhz(
            mem_val
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or("The memory offset must be a number.")?
                .round() as i32,
        ),
        MemMode::OffsetPct => MemorySpec::OffsetPct(
            mem_val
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
    fn memory_offsets_accept_decimal_commas_without_joining_digits() {
        let build = |mode, value| build_custom_profile("uv-900", "UV", "900", "", mode, value);
        assert_eq!(
            build(MemMode::OffsetPct, "1,5").unwrap().memory,
            MemorySpec::OffsetPct(1.5)
        );
        assert_eq!(
            build(MemMode::OffsetMhz, "\u{2212}10,5").unwrap().memory,
            MemorySpec::OffsetMhz(-11)
        );
        assert!(build(MemMode::OffsetPct, "1,2.3").is_err());
    }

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
        assert_eq!(
            edit_apply_mode_for(Some(&session(&id)), Some(&id), &id),
            Some(ApplyMode::Daily)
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

    #[test]
    fn every_family_has_all_goals_and_strengths() {
        let presets = VettedPresetDto::all();
        for fam in preset_families(&VettedPresetDto::all()) {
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
        let labels: Vec<_> = STRENGTHS.iter().map(|r| strength_name(*r)).collect();
        assert_eq!(labels, ["Gentle", "Standard", "Strong", "Max"]);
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
        assert_eq!(id.len(), ProfileId::MAX_LEN);
        let next = profile_id_from_name(&long, |s| s == id);
        assert_eq!(next, format!("{}-2", "a".repeat(ProfileId::MAX_LEN - 2)));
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
    fn the_crash_banner_claims_stock_only_when_it_is_confirmed() {
        assert!(crash_banner_text("Balanced", true).contains("back at Stock."));
        assert!(crash_banner_text("Balanced", false).contains("couldn't confirm"));
    }

    #[test]
    fn only_adaptive_profiles_from_another_capture_need_a_rebuild() {
        let curve = |shift: u32| millivolt_shared::ReferenceCurveDocument {
            doc_type: None,
            format_version: None,
            app_version: None,
            saved_at: None,
            gpu_name: Some("test".into()),
            gpu_pci_ids: Some("ids".into()),
            temp_c: None,
            curve: (0..=100)
                .map(|i| millivolt_shared::StockCurvePoint {
                    mv: 500 + i * 6,
                    mhz: 180 + i * 30 - u32::from(i == 60) * shift,
                })
                .collect(),
        };
        let mut p = millivolt_desktop_core::core::stock_profile();
        assert!(!needs_rebuild(Some(&curve(0)), &p));
        p.curve = millivolt_shared::adaptive::request(&curve(0), 950, 2700).unwrap();
        assert!(!needs_rebuild(Some(&curve(0)), &p));
        assert!(needs_rebuild(Some(&curve(15)), &p));
        assert!(!needs_rebuild(None, &p), "nothing to compare with yet");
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
    fn preset_selection_only_preselects_active_preset_and_toggles_off() {
        let presets = VettedPresetDto::all();
        let sample = &presets[0];
        let sample_id = ProfileId::new(sample.id.clone()).unwrap();
        let custom_id = ProfileId::new("my-auto-tune").unwrap();

        // Stock and custom profiles leave no built-in preset selected.
        assert!(initial_preset_selection(None, &presets).is_none());
        assert!(initial_preset_selection(Some(&ActiveTuningState::Stock), &presets).is_none());
        assert!(
            initial_preset_selection(
                Some(&ActiveTuningState::DailyActive {
                    profile_id: custom_id,
                }),
                &presets,
            )
            .is_none()
        );

        // An actively applied built-in preset pre-selects itself.
        let active = initial_preset_selection(
            Some(&ActiveTuningState::SessionActive {
                profile_id: sample_id,
            }),
            &presets,
        );
        assert_eq!(active.map(|p| p.id.as_str()), Some(sample.id.as_str()));

        // Clicking toggles selection on, switches between goals, and de-selects on repeat click.
        let picked = toggle_goal_selection(None, PresetGoal::PowerCutSamePerf);
        assert_eq!(picked, Some(PresetGoal::PowerCutSamePerf));
        let switched = toggle_goal_selection(picked, PresetGoal::DeepPowerCut);
        assert_eq!(switched, Some(PresetGoal::DeepPowerCut));
        let cleared = toggle_goal_selection(switched, PresetGoal::DeepPowerCut);
        assert_eq!(cleared, None);
    }

    #[test]
    fn plural_wording() {
        assert_eq!(plural(1, "crash", "crashes"), "1 crash");
        assert_eq!(plural(2, "crash", "crashes"), "2 crashes");
    }
}
