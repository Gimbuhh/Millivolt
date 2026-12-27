//! Root window view: sidebar, integrated title bar and the active page. All state comes from
//! the shared `AppCore`; this view only renders it and forwards user actions to the backend.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Pixels, Render,
    ScrollHandle, SharedString, Subscription, Task, Window, div, point, prelude::*, px,
};
use millivolt_desktop_core::core::{AppCore, DesktopStateSnapshot};
use millivolt_desktop_core::trend::GpuTrend;
use millivolt_shared::{
    ComponentId, HotkeyAction, OverlayLayout, OverlayVisibilityMode, PresetGoal, PresetRiskTier,
    ProfileId, SavedWindowBounds, TelemetrySnapshot,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tracing::warn;

use crate::overlay_preview::HudPreview;
use crate::settings::PendingConflict;
use crate::sidebar::{Panel, TrendMetric};
use crate::text_field::{Submit, TextField};
use crate::theme::{CORAL, CORAL_SOFT, app_bg, c, ca, mica_tint, mint, text, white};
use crate::tuning::{CustomForm, applied_profile, initial_preset_selection, preset_for_id};
use crate::widgets::{Btn, banner, banner_text, button_sm};

#[derive(Clone)]
pub(crate) enum DeleteItem {
    Profile(ProfileId),
    Layout(String),
    Benchmark(String),
    Stress(String),
    Search(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavTab {
    Tuning,
    AutoTune,
    Overlay,
    Settings,
    Benchmark,
    StressTest,
    Components,
}

impl NavTab {
    const COUNT: usize = 7;
}

/// Slider identities, used to remember each track's on-screen bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SliderKey {
    OverlaySize,
    OverlayOpacity,
    OverlayMargin,
    LogonDelay,
}

pub struct MainView {
    pub core: Arc<AppCore>,
    pub snapshot: DesktopStateSnapshot,
    pub tab: NavTab,
    pub(crate) profile_scroll: ScrollHandle,
    /// One scroll handle per sidebar page so each tab remembers its own scroll offset.
    pub(crate) scroll_handles: [ScrollHandle; NavTab::COUNT],
    /// Window uses the Mica backdrop (Windows 11 22H2+), so the root paints a translucent tint.
    pub mica: bool,
    pub slider_bounds: HashMap<SliderKey, Rc<Cell<Bounds<Pixels>>>>,
    /// Slider whose drag is in progress (only it reacts to pointer moves).
    pub dragging_slider: Option<SliderKey>,
    /// Tag of the service action in flight (buttons disable while set).
    pub busy: Option<&'static str>,
    /// Last action error, shown in a dismissible banner above the page.
    pub toast_error: Option<String>,
    /// Updates page: the component whose **Remove** is waiting for confirmation.
    pub confirm_remove: Option<ComponentId>,
    /// Updates page: the PawnIO driver **Update**, **Repair** or **Roll back** waiting for
    /// confirmation (it replaces PawnIO for every app that uses it).
    pub confirm_pawnio: Option<crate::components::PawnIoChange>,
    /// Tuning page: **Capture** is waiting for confirmation, because adaptive profiles were made
    /// from the saved Stock curve.
    pending_delete: Option<DeleteItem>,
    history_task: Option<Task<()>>,
    settings_tail: Option<futures::channel::oneshot::Receiver<()>>,
    pub confirm_capture: bool,
    pub confirm_daily: Option<millivolt_shared::TuningProfile>,
    /// Short confirmation shown at the bottom of the window for a few seconds.
    pub notice: Option<SharedString>,
    notice_generation: u64,
    /// Root focus target; holds keyboard focus while a shortcut is being recorded.
    pub focus: FocusHandle,

    // Sidebar graph: last minute of GPU readings (seeded from the backend, then appended).
    pub trend: GpuTrend,
    pub trend_metric: TrendMetric,
    pub trend_hover: Option<usize>,
    pub trend_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Right edge of the footer's **Power** reading. The graph lines up with it.
    pub trend_edge: Rc<Cell<Pixels>>,
    /// The active profile in the title bar. The favorites open below it.
    pub profile_bounds: Rc<Cell<Bounds<Pixels>>>,

    // Tuning page
    pub goal: Option<PresetGoal>,
    pub strength: PresetRiskTier,
    pub strength_open: bool,
    pub selected_family: Option<String>,
    pub family_menu_open: bool,
    pub custom_form: Option<CustomForm>,
    pub tuning_advanced: bool,

    /// The window is too narrow for two card columns (set on every render).
    pub narrow: bool,
    pub wide: bool,
    pub split_tuning: bool,
    pub panel: Option<Panel>,
    pub editing_favorites: bool,
    pub panel_focus: FocusHandle,

    // Settings page
    pub settings_tab: crate::settings::SettingsTab,
    pub recording: Option<HotkeyAction>,
    pub recorder_hint: Option<&'static str>,
    pub pending_conflict: Option<PendingConflict>,
    pub pid_field: Entity<TextField>,
    pub pid_error: Option<String>,
    /// Logon-delay slider value while dragging; sent to the service on release.
    pub logon_delay_draft: Option<u32>,

    // Overlay page
    pub save_copy_field: Option<(Entity<TextField>, Subscription)>,
    pub overlay_advanced: bool,
    pub display_menu_open: bool,
    pub hud_preview: HudPreview,

    // Benchmark page
    pub bench: crate::benchmark::BenchForm,
    // Auto-tune page
    pub profile_import: Option<millivolt_desktop_core::core::ImportPreview>,
    pub tune_confirm: Option<crate::auto_tune::Confirm>,
    /// The results to search for, in `AutoTuneGoal::ALL` order (Balanced, Efficiency,
    /// Performance).
    pub tune_goals: [bool; 3],
    /// Completed Auto-tune runs archived on disk, newest first.
    pub tune_history: Vec<millivolt_desktop_core::core::AutoTuneRecord>,
    /// Whether the **Past runs** archive view is open on the Auto-tune tab.
    pub tune_history_open: bool,
    /// Expanded run ID in **Past runs** on the Auto-tune page.
    pub expanded_tune_run: Option<String>,
    /// Which verified result is highlighted on the Stock vs Target clock curve.
    pub tune_curve_goal: usize,
    // Stress test page
    pub stress: crate::stress::StressForm,

    /// Most recent visible, non-minimized window bounds; flushed on close/quit and
    /// debounced after move/resize.
    last_window_bounds: Rc<RefCell<Option<SavedWindowBounds>>>,
    bounds_save_task: Option<Task<()>>,

    _subscriptions: Vec<Subscription>,
}

impl MainView {
    pub fn new(
        core: Arc<AppCore>,
        mica: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = core.snapshot();
        crate::theme::set_active_theme(snapshot.settings.theme, snapshot.settings.accent);
        {
            // Opening the window checks the driver again (an update may have happened while
            // only the tray was running).
            let core = Arc::clone(&core);
            std::thread::spawn(move || core.check_driver());
        }
        let trend = core.gpu_trend();
        let slider_bounds = [
            SliderKey::OverlaySize,
            SliderKey::OverlayOpacity,
            SliderKey::OverlayMargin,
            SliderKey::LogonDelay,
        ]
        .into_iter()
        .map(|k| (k, Rc::new(Cell::new(Bounds::default()))))
        .collect();

        let last_window_bounds: Rc<RefCell<Option<SavedWindowBounds>>> =
            Rc::new(RefCell::new(snapshot.settings.window_bounds.clone()));

        // Save window position and size before closing via the X button or Alt+F4.
        {
            let core_close = Arc::clone(&core);
            let last_close = Rc::clone(&last_window_bounds);
            window.on_window_should_close(cx, move |window, cx| {
                let bounds = crate::shell::capture_window_bounds(window, cx)
                    .or_else(|| last_close.borrow().clone());
                if let Some(bounds) = bounds {
                    core_close.save_window_bounds(bounds);
                }
                true
            });
        }

        // Track move/resize/maximize changes and persist once dragging settles.
        let bounds_obs = cx.observe_window_bounds(window, |this, window, cx| {
            let Some(bounds) = crate::shell::capture_window_bounds(window, cx) else {
                return;
            };
            {
                let mut last = this.last_window_bounds.borrow_mut();
                if last.as_ref() == Some(&bounds) {
                    return;
                }
                *last = Some(bounds);
            }
            this.bounds_save_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let bounds = this.last_window_bounds.borrow().clone();
                    if let Some(bounds) = bounds {
                        this.edit_settings(cx, move |core| {
                            core.save_window_bounds(bounds);
                            Ok(())
                        });
                    }
                });
            }));
        });

        // The frame (and so the Mica tint) follows the app's mode, not the Windows theme. GPUI
        // re-applies the system theme whenever it changes, so set it again then.
        set_window_frame(window);
        let appearance = window.observe_window_appearance(|window, _cx| set_window_frame(window));

        let pid_initial = snapshot
            .settings
            .manual_pid
            .map(|p| p.to_string())
            .unwrap_or_default();
        let pid_field = cx.new(|cx| {
            TextField::new(cx, &pid_initial, "Process ID")
                .digits(10)
                .monospace()
        });
        let pid_submit = cx.subscribe(&pid_field, |this, _, _: &Submit, cx| this.submit_pid(cx));

        // Keep Strength and Card family aligned with an actively applied built-in preset,
        // while always starting with no preset row pre-selected (active presets show "In use").
        let svc = snapshot.service_state.as_ref();
        let preset =
            initial_preset_selection(svc.map(|s| &s.active_tuning), &snapshot.vetted_presets);
        let mut view = Self {
            history_task: None,
            core,
            tab: NavTab::Tuning,
            profile_scroll: ScrollHandle::new(),
            scroll_handles: std::array::from_fn(|_| ScrollHandle::new()),
            mica,
            slider_bounds,
            dragging_slider: None,
            busy: None,
            toast_error: None,
            confirm_remove: None,
            confirm_pawnio: None,
            pending_delete: None,
            settings_tail: None,
            confirm_capture: false,
            confirm_daily: None,
            notice: None,
            notice_generation: 0,
            focus: cx.focus_handle(),
            trend,
            trend_metric: TrendMetric::default(),
            trend_hover: None,
            trend_bounds: Rc::new(Cell::new(Bounds::default())),
            trend_edge: Rc::new(Cell::new(px(0.))),
            profile_bounds: Rc::new(Cell::new(Bounds::default())),
            goal: None,
            strength_open: false,
            strength: preset.map_or(PresetRiskTier::Moderate, |p| p.risk),
            selected_family: preset.map(|p| p.family.clone()),
            family_menu_open: false,
            custom_form: None,
            tuning_advanced: false,
            recording: None,
            recorder_hint: None,
            pending_conflict: None,
            pid_field,
            pid_error: None,
            logon_delay_draft: None,
            save_copy_field: None,
            overlay_advanced: false,
            display_menu_open: false,
            hud_preview: HudPreview::default(),
            bench: crate::benchmark::BenchForm::default(),
            profile_import: None,
            tune_confirm: None,
            tune_goals: [true; 3],
            tune_history: vec![],
            tune_history_open: false,
            expanded_tune_run: None,
            tune_curve_goal: 0,
            stress: crate::stress::StressForm::new(vec![]),
            settings_tab: crate::settings::SettingsTab::default(),
            narrow: false,
            wide: false,
            split_tuning: false,
            panel: None,
            editing_favorites: false,
            panel_focus: cx.focus_handle(),
            snapshot,
            last_window_bounds,
            bounds_save_task: None,
            _subscriptions: vec![bounds_obs, appearance, pid_submit],
        };
        view.reload_history(cx);
        view
    }

    /// The latest refresh supersedes any outstanding disk read. Keep showing the previous
    /// history until all three lists are ready, including comparisons on Tuning.
    pub(crate) fn reload_history(&mut self, cx: &mut Context<Self>) {
        self.bench.last_completed = self.snapshot.bench.completed_runs;
        let core = self.core.clone();
        let task = cx.background_spawn(async move {
            (
                core.benchmark_sessions(),
                core.stress_results(),
                core.auto_tune_history(),
            )
        });
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let (sessions, records, runs) = task.await;
            let _ = this.update(cx, |v, cx| {
                v.bench.sessions = sessions;
                v.stress.records = records;
                v.tune_history = runs;
                if v.bench
                    .viewing
                    .as_ref()
                    .is_some_and(|id| !v.bench.sessions.iter().any(|r| &r.id == id))
                {
                    v.bench.viewing = None;
                }
                if v.stress
                    .viewing
                    .as_ref()
                    .is_some_and(|id| !v.stress.records.iter().any(|r| &r.id == id))
                {
                    v.stress.viewing = None;
                }
                if v.expanded_tune_run
                    .as_ref()
                    .is_some_and(|id| !v.tune_history.iter().any(|r| &r.id == id))
                {
                    v.expanded_tune_run = None;
                }
                cx.notify();
            });
        }));
    }

    /// Persist the latest observed window bounds to `settings.json` (if any).
    pub fn flush_window_bounds(&mut self) {
        self.bounds_save_task = None;
        if let Some(bounds) = self.last_window_bounds.borrow().clone() {
            self.core.save_window_bounds(bounds);
        }
    }

    /// Capture live window bounds (falling back to the last observed visible bounds) and persist
    /// them immediately before quitting.
    pub fn save_window_bounds_now(&mut self, window: &Window, cx: &App) {
        if let Some(bounds) = crate::shell::capture_window_bounds(window, cx) {
            *self.last_window_bounds.borrow_mut() = Some(bounds);
        }
        self.flush_window_bounds();
    }

    /// Run a backend call that may block (a `hw-service` pipe round-trip) off the UI thread.
    /// Buttons disable while it runs; an error lands in the banner, success shows `ok` briefly.
    pub fn run_action(
        &mut self,
        tag: &'static str,
        ok: Option<&'static str>,
        cx: &mut Context<Self>,
        action: impl FnOnce(&AppCore) -> Result<(), String> + Send + 'static,
    ) {
        self.background_action(tag, cx, action, move |this, (), cx| {
            if let Some(message) = ok {
                this.show_notice(message, cx);
            }
        });
    }

    pub(crate) fn background_action<T: Send + 'static>(
        &mut self,
        tag: &'static str,
        cx: &mut Context<Self>,
        action: impl FnOnce(&AppCore) -> Result<T, String> + Send + 'static,
        finish: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(tag);
        self.toast_error = None;
        cx.notify();
        self.queue_edit(cx, action, move |this, result, cx| {
            this.busy = None;
            match result {
                Ok(value) => finish(this, value, cx),
                Err(err) => {
                    warn!(action=tag,error=%err,"action failed");
                    this.toast_error = Some(err);
                }
            }
        });
    }

    /// Serialize edits in click order. Each detached worker completes even if its page closes.
    pub(crate) fn edit_settings<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&AppCore) -> Result<T, String> + Send + 'static,
    ) {
        self.queue_edit(cx, edit, |this, result, _| {
            if let Err(message) = result {
                this.toast_error = Some(message);
            }
        });
    }

    fn queue_edit<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&AppCore) -> Result<T, String> + Send + 'static,
        finish: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        let (done, next) = futures::channel::oneshot::channel();
        let prior = self.settings_tail.replace(next);
        let core = self.core.clone();
        let task = cx.background_spawn(async move {
            if let Some(wait) = prior {
                let _ = wait.await;
            }
            let result = edit(&core);
            let _ = done.send(());
            result
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                finish(this, result, cx);
                this.refresh(cx);
            });
        })
        .detach();
    }

    pub fn local_result<T>(&mut self, result: Result<T, String>, cx: &mut Context<Self>) {
        self.toast_error = result.err();
        self.refresh(cx);
    }

    /// Show a short confirmation at the bottom of the window; it clears itself after a moment
    /// unless a newer one replaced it.
    pub fn show_notice(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice = Some(msg.into());
        self.notice_generation += 1;
        let generation = self.notice_generation;
        let timer = cx.background_executor().timer(Duration::from_millis(2600));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_generation == generation {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Shortcut recorder: while recording, the root holds focus and gets every key press.
    fn on_root_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recording.is_some() {
            let mut key = event.keystroke.clone();
            if window.modifiers().shift
                && let Some(digit) = millivolt_win32::hotkey::shifted_digit(&key.key)
            {
                key.key = digit.to_string();
                key.modifiers.shift = true;
            }
            self.handle_recorder_key(&key, cx);
            cx.stop_propagation();
            return;
        }
        // Keyboard navigation: Tab and Shift+Tab move between controls; Enter or Space
        // clicks the focused one (GPUI's keyboard click).
        let ks = &event.keystroke;
        if ks.key == "escape" && self.panel.is_some() {
            self.panel = None;
            self.focus.focus(window, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if ks.key == "escape"
            && (self.family_menu_open
                || self.display_menu_open
                || self.bench.history_menu_open
                || self.pending_delete.is_some()
                || self.confirm_daily.is_some())
        {
            self.family_menu_open = false;
            self.display_menu_open = false;
            self.bench.history_menu_open = false;
            self.pending_delete = None;
            self.confirm_daily = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if ks.key == "tab" && !ks.modifiers.control && !ks.modifiers.alt {
            if ks.modifiers.shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            cx.stop_propagation();
        }
    }

    /// Align the Tuning preset picker after the active profile changes: keep the user's
    /// selection only if they just applied that preset; otherwise clear it so no preset is
    /// pre-selected unexpectedly.
    fn sync_preset_selection(&mut self, profile_id: Option<&ProfileId>) {
        if let Some(p) =
            profile_id.and_then(|id| preset_for_id(&self.snapshot.vetted_presets, id.as_str()))
        {
            if self.goal != Some(p.goal) {
                self.goal = None;
            }
            self.strength = p.risk;
            self.selected_family = Some(p.family.clone());
        } else {
            self.goal = None;
        }
    }

    /// Full refresh from the backend (state/present-mode change or after a user action).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let prev_active = applied_profile(&self.snapshot).0;
        self.snapshot = self.core.snapshot();
        let next_active = applied_profile(&self.snapshot).0;
        if prev_active != next_active && !self.snapshot.bench.running {
            self.sync_preset_selection(next_active.as_ref());
        }
        // A deleted profile has no row left to clear it with.
        let core = &self.core;
        self.bench
            .selected
            .retain(|id| core.profile_for_apply(id).is_some());
        self.hud_preview.invalidate();
        cx.notify();
    }

    pub fn set_telemetry(&mut self, snap: TelemetrySnapshot, cx: &mut Context<Self>) {
        self.trend.push(&snap);
        self.snapshot.telemetry = Some(snap);
        self.hud_preview.invalidate();
        cx.notify();
    }

    /// Apply an edit to the active overlay layout through the backend (validated + persisted).
    /// While a slider is dragged it is only shown; [`Self::save_active_layout`] saves it on
    /// release, so a drag writes the file once.
    pub fn patch_layout(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut OverlayLayout)) {
        let mut next = self.snapshot.active_layout.clone();
        edit(&mut next);
        if next == self.snapshot.active_layout {
            return;
        }
        match self.core.show_overlay_layout(next.clone()) {
            Ok(()) if self.dragging_slider.is_none() => {
                self.edit_settings(cx, move |core| core.persist_shown_layout(&next))
            }
            Ok(()) => (),
            Err(err) => self.toast_error = Some(err),
        }
        self.refresh(cx);
    }

    pub fn save_active_layout(&mut self, cx: &mut Context<Self>) {
        let layout = self.snapshot.active_layout.clone();
        self.edit_settings(cx, move |core| core.persist_shown_layout(&layout));
    }

    pub fn set_overlay_mode(&mut self, mode: OverlayVisibilityMode, cx: &mut Context<Self>) {
        self.edit_settings(cx, move |core| Ok(core.set_overlay_visibility_mode(mode)));
    }

    pub fn scroll_tab_to_top(&self, tab: NavTab) {
        self.scroll_handles[tab as usize].set_offset(point(px(0.), px(0.)));
    }

    pub fn switch_tab(&mut self, tab: NavTab, cx: &mut Context<Self>) {
        self.panel = None;
        let same_tab = self.tab == tab;
        let leaving_tune_history = self.tab == NavTab::AutoTune && self.tune_history_open;
        self.cancel_recording();
        self.family_menu_open = false;
        self.display_menu_open = false;
        self.bench.history_menu_open = false;
        self.strength_open = false;
        self.confirm_remove = None;
        self.confirm_pawnio = None;
        self.confirm_capture = false;
        self.pending_delete = None;
        self.confirm_daily = None;
        if tab != NavTab::Overlay {
            self.hud_preview.release(cx);
        }
        self.profile_import = None;
        self.tune_confirm = None;
        self.tune_history_open = false;
        self.tab = tab;
        if same_tab || leaving_tune_history {
            self.scroll_tab_to_top(tab);
        }
        self.hud_preview.invalidate();
        if tab == NavTab::Components {
            self.load_components(cx);
        }
        if matches!(tab, NavTab::Components | NavTab::Settings) {
            self.core.refresh_stream_deck();
        }
        if matches!(
            tab,
            NavTab::Benchmark | NavTab::AutoTune | NavTab::StressTest
        ) {
            self.reload_history(cx);
        }
        cx.notify();
    }

    pub fn reset_to_stock(&mut self, cx: &mut Context<Self>) {
        // Undervolt can't be turned on in Safe Mode or without an everyday profile.
        let can_return = self.snapshot.service_state.as_ref().is_some_and(|v| {
            v.daily_profile.is_some()
                && !matches!(v.safety, millivolt_shared::SafetyState::SafeMode { .. })
        });
        let message = if can_return {
            "Your GPU is at Stock. Turn Undervolt on to use your everyday profile again"
        } else {
            "Your GPU is at Stock"
        };
        self.run_action("reset", Some(message), cx, |core| {
            core.reset_to_stock(millivolt_shared::GpuSelector::Index(0))
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
    }

    /// Re-apply the stored everyday profile (the title bar's Undervolt switch).
    pub fn apply_everyday_profile(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self
            .snapshot
            .service_state
            .as_ref()
            .and_then(|v| v.daily_profile.clone())
        else {
            return;
        };
        self.apply(profile, millivolt_shared::ApplyMode::Daily, cx);
    }

    /// Apply a starred profile as the everyday profile (sidebar quick-select).
    pub fn apply_favorite(&mut self, id: millivolt_shared::ProfileId, cx: &mut Context<Self>) {
        let Some(profile) = self.core.profile_for_apply(&id) else {
            return;
        };
        self.apply(profile, millivolt_shared::ApplyMode::Daily, cx);
    }

    pub(crate) fn request_delete(&mut self, item: DeleteItem, cx: &mut Context<Self>) {
        self.pending_delete = Some(item);
        cx.notify();
    }

    fn render_delete_warning(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let label = match self.pending_delete.as_ref()? {
            DeleteItem::Profile(id) => format!("profile {} and its history", id.as_str()),
            DeleteItem::Layout(id) => format!("layout {id}"),
            DeleteItem::Benchmark(id) => format!("benchmark {id}"),
            DeleteItem::Stress(id) => format!("stress test {id}"),
            DeleteItem::Search(id) => format!("Auto-tune run {id}"),
        };
        Some(
            banner(CORAL)
                .mx(px(28.))
                .mt(px(18.))
                .child(banner_text(
                    "Confirm deletion",
                    format!("Delete {label}? This cannot be undone."),
                    CORAL_SOFT,
                ))
                .child(button_sm(
                    "delete-cancel",
                    "Cancel",
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.pending_delete = None;
                        cx.notify();
                    }),
                ))
                .child(button_sm(
                    "delete-confirm",
                    "Delete",
                    Btn::Danger,
                    self.busy.is_none(),
                    cx.listener(|this, _, _, cx| {
                        let Some(item) = this.pending_delete.take() else {
                            return;
                        };
                        this.background_action(
                            "delete",
                            cx,
                            move |core| {
                                match &item {
                                    DeleteItem::Profile(id) => {
                                        core.delete_custom_profile(id)?;
                                    }
                                    DeleteItem::Layout(id) => {
                                        core.delete_overlay_layout(id)?;
                                    }
                                    DeleteItem::Benchmark(id) => {
                                        core.delete_benchmark_session(id)?
                                    }
                                    DeleteItem::Stress(id) => core.delete_stress_result(id)?,
                                    DeleteItem::Search(id) => core.delete_auto_tune_record(id)?,
                                }
                                Ok(item)
                            },
                            |this, item, cx| {
                                match item {
                                    DeleteItem::Benchmark(_)
                                    | DeleteItem::Stress(_)
                                    | DeleteItem::Search(_) => this.reload_history(cx),
                                    _ => {}
                                }
                                this.show_notice("Deleted", cx);
                            },
                        );
                    }),
                )),
        )
    }

    fn render_daily_warning(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let profile = self.confirm_daily.as_ref()?;
        Some(
            banner(CORAL)
                .mx(px(28.))
                .mt(px(18.))
                .child(banner_text(
                    "Stress test failed",
                    format!(
                        "{} failed on this card. Use these settings every day anyway?",
                        profile.name
                    ),
                    CORAL_SOFT,
                ))
                .child(button_sm(
                    "daily-cancel",
                    "Cancel",
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.confirm_daily = None;
                        cx.notify();
                    }),
                ))
                .child(button_sm(
                    "daily-confirm",
                    "Use every day",
                    Btn::Secondary,
                    self.busy.is_none(),
                    cx.listener(|this, _, _, cx| {
                        if let Some(profile) = this.confirm_daily.take() {
                            this.apply_confirmed(profile, millivolt_shared::ApplyMode::Daily, cx);
                        }
                    }),
                )),
        )
    }

    fn render_error(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let err = self.toast_error.clone()?;
        Some(
            banner(CORAL)
                .child(banner_text("Something went wrong", err, CORAL_SOFT))
                .child(button_sm(
                    "toast-dismiss",
                    "Dismiss",
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.toast_error = None;
                        cx.notify();
                    }),
                )),
        )
    }

    fn render_notice(&self) -> Option<impl IntoElement> {
        let msg = self.notice.clone()?;
        Some(
            div()
                .absolute()
                .bottom(px(18.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(14.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(white(0.11))
                        .bg(crate::theme::notice_bg())
                        .shadow_lg()
                        .text_size(px(12.5))
                        .text_color(c(text()))
                        .child(div().size(px(7.)).rounded_full().bg(c(mint())))
                        .child(msg),
                ),
        )
    }
}

impl Render for MainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode_changed = crate::theme::active_theme() != self.snapshot.settings.theme;
        crate::theme::set_active_theme(self.snapshot.settings.theme, self.snapshot.settings.accent);
        if mode_changed {
            set_window_frame(window);
        }
        // Sidebar, page padding and two 280 px cards need about 860 px.
        self.wide = f32::from(window.viewport_size().width) >= 1280.;
        self.split_tuning = window.viewport_size().width >= px(1050.);
        self.narrow = f32::from(window.viewport_size().width) < 860.;
        if self.tab == NavTab::Overlay && self.hud_preview.needs_render(window) {
            let frames = self.core.preview_frames();
            let s = &self.snapshot;
            self.hud_preview.prepare(
                &s.active_layout.with_accent(s.settings.accent),
                self.snapshot.telemetry.as_ref(),
                &frames,
                window,
                cx,
            );
        }
        let page = match self.tab {
            NavTab::Tuning => self
                .render_tuning(f32::from(window.viewport_size().height) < 730., cx)
                .into_any_element(),
            NavTab::Overlay => self
                .render_overlay_page(f32::from(window.viewport_size().width), cx)
                .into_any_element(),
            NavTab::Settings => self.render_settings(cx).into_any_element(),
            NavTab::AutoTune => self.render_auto_tune(cx).into_any_element(),
            NavTab::Benchmark => self.render_benchmark(cx).into_any_element(),
            NavTab::StressTest => self.render_stress(cx).into_any_element(),
            NavTab::Components => self.render_components(cx).into_any_element(),
        };
        let bg = if self.mica {
            ca(app_bg(), mica_tint())
        } else {
            c(app_bg())
        };
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_root_key_down))
            .relative()
            .flex()
            .size_full()
            .overflow_hidden()
            .bg(bg)
            .font_family(crate::theme::ui_font())
            .text_color(c(text()))
            .flex_col()
            .child(self.render_titlebar(window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_sidebar(window.viewport_size().height - px(90.), cx))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            // Pinned above the scrolling page, so an error from a button far
                            // down the page is seen where the user is.
                            .children(self.render_delete_warning(cx))
                            .children(self.render_daily_warning(cx))
                            .children(self.render_error(cx).map(|banner| {
                                div()
                                    .flex_none()
                                    .px(px(28.))
                                    .pt(px(18.))
                                    .child(div().max_w(px(1080.)).mx_auto().child(banner))
                            }))
                            .children(self.render_file_recovery(cx).map(|banner| {
                                div()
                                    .flex_none()
                                    .px(px(28.))
                                    .pt(px(18.))
                                    .child(div().max_w(px(1080.)).mx_auto().child(banner))
                            }))
                            .child(
                                div()
                                    // One tracked scroll handle per page: switching tabs keeps
                                    // each page's own position without leaking offsets across tabs.
                                    .id(("main-scroll", self.tab as usize))
                                    .debug_selector(|| "page-scroll".into())
                                    .track_scroll(&self.scroll_handles[self.tab as usize])
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .px(px(28.))
                                    .pt(px(18.))
                                    .pb(px(32.))
                                    .child(
                                        div()
                                            .debug_selector(|| "page-body".into())
                                            .max_w(px(1080.))
                                            .mx_auto()
                                            .child(page),
                                    ),
                            )
                            .children(self.render_notice()),
                    ),
            )
            .child(self.render_footer(cx))
            .when_some(self.panel, |d, panel| match panel {
                Panel::Favorites => d.child(self.favorites_panel(window, cx)),
                Panel::Trend => d.child(self.trend_panel(window, cx)),
            })
    }
}

impl Drop for MainView {
    fn drop(&mut self) {
        // Closing the window mid-recording must not leave the global hotkeys switched off.
        if self.recording.is_some() {
            self.core.set_hotkeys_suspended(false);
        }
    }
}

pub fn short_gpu_name(raw: Option<&str>) -> SharedString {
    let Some(raw) = raw.filter(|r| !r.trim().is_empty()) else {
        return "NVIDIA GPU".into();
    };
    // Mock telemetry names start with "Mock "; the titlebar already shows a "Demo data" chip.
    let name = raw.trim();
    let name = name.strip_prefix("Mock ").unwrap_or(name);
    let name = name.strip_prefix("NVIDIA ").unwrap_or(name);
    name.trim_end_matches(" (Mock)").trim().to_string().into()
}

/// Raw `HWND` value of a GPUI window (0 if unavailable).
fn set_window_frame(window: &Window) {
    let dark = crate::theme::active_theme() == millivolt_shared::AppTheme::Dark;
    millivolt_win32::dwm::set_dark_window_frame(hwnd_of(window), dark);
}

pub fn hwnd_of(window: &Window) -> isize {
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::short_gpu_name;

    #[test]
    fn gpu_name_is_shortened_for_the_sidebar() {
        assert_eq!(
            short_gpu_name(Some("NVIDIA GeForce RTX 5070 Ti")).as_ref(),
            "GeForce RTX 5070 Ti"
        );
        assert_eq!(
            short_gpu_name(Some("NVIDIA GeForce RTX 5070 Ti (Mock)")).as_ref(),
            "GeForce RTX 5070 Ti"
        );
        assert_eq!(
            short_gpu_name(Some("Mock NVIDIA GeForce RTX 5070 Ti")).as_ref(),
            "GeForce RTX 5070 Ti"
        );
        assert_eq!(
            short_gpu_name(Some("NVIDIA RTX A2000")).as_ref(),
            "RTX A2000"
        );
        assert_eq!(short_gpu_name(None).as_ref(), "NVIDIA GPU");
    }
}

#[cfg(all(test, debug_assertions))]
#[gpui::test]
fn desktop_pages_fit_scaled_windows(cx: &mut gpui::TestAppContext) {
    use millivolt_desktop_core::{
        core::AppCoreConfig, service_bridge::MockServiceBridge, storage::DesktopPaths,
    };
    let root = std::env::temp_dir().join(format!("millivolt-layout-{}", std::process::id()));
    let core = AppCore::with_service(
        AppCoreConfig::headless_test(DesktopPaths::from_root(root.clone())),
        Arc::new(MockServiceBridge::new()),
    );
    core.refresh_service_state(false);
    core.refresh_components().unwrap();
    let (view, cx) = cx.add_window_view(move |window, cx| MainView::new(core, false, window, cx));
    cx.run_until_parked();
    // The switch inside the Overlay button changes the overlay without opening the page.
    cx.run_until_parked();
    let state = |v: &MainView| (v.tab, v.core.snapshot().overlay_visibility_mode);
    let (tab, mode) = view.read_with(cx, |v, _| state(v));
    assert_ne!(tab, NavTab::Overlay);
    let at = cx.debug_bounds("overlay-switch").unwrap().center();
    cx.simulate_click(at, gpui::Modifiers::none());
    let (after, toggled) = view.read_with(cx, |v, _| state(v));
    assert_eq!(after, tab);
    assert_ne!(toggled, mode);
    let nav_overlay = cx.debug_bounds("nav-overlay").unwrap().center();
    cx.simulate_click(nav_overlay, gpui::Modifiers::none());
    assert_eq!(view.read_with(cx, |v, _| v.tab), NavTab::Overlay);
    view.update(cx, |v, cx| {
        use millivolt_desktop_core::core::{
            AutoTuneGoal as Goal, AutoTuneRecommendation, AutoTuneRecord,
        };
        let mut run = AutoTuneRecord {
            context: None,
            app_version: None,
            schema_version: millivolt_shared::BENCH_SCHEMA_VERSION,
            id: "layout-test".into(),
            created_unix_s: 1,
            gpu_name: "Mock GPU".into(),
            duration_s: Some(3600),
            stock: Default::default(),
            results: vec![],
        };
        run.stock.fps = 120.;
        run.stock.watts = 250.;
        for (i, goal) in [Goal::Efficiency, Goal::Balanced, Goal::Performance]
            .into_iter()
            .enumerate()
        {
            let profile = crate::tuning::preset_to_profile(&v.snapshot.vetted_presets[i]).unwrap();
            let mut measured = run.stock;
            measured.fps += i as f64;
            measured.watts -= 20.;
            let mut custom = profile.clone();
            custom.id = millivolt_shared::ProfileId::new(format!("layout-{i}")).unwrap();
            custom.name = format!("Auto-tuned {} ({})", i + 1, goal.name());
            custom.curve = millivolt_shared::CurveSpec::Custom {
                max_mv: 850 + i as u32 * 50,
                mhz_at_max: Some(2750),
            };
            custom.description.clear();
            custom.memory = millivolt_shared::MemorySpec::OffsetMhz(3000);
            v.snapshot.settings.custom_profiles.push(custom);
            run.results.push(AutoTuneRecommendation {
                goals: vec![goal],
                profile,
                measured,
            });
        }
        use millivolt_shared::{
            BenchMode, BenchQueueDefinition, BenchSession, PriorTuning, ProfileResult,
            ProfileSummary, SessionStatus, StressRecord, StressStatus,
        };
        let profile = run.results[0].profile.clone();
        let mut measured = ProfileResult::new(profile.clone());
        measured.summary = Some(ProfileSummary {
            runs: 1,
            ..Default::default()
        });
        v.bench.sessions = vec![BenchSession {
            context: None,
            app_version: None,
            schema_version: millivolt_shared::BENCH_SCHEMA_VERSION,
            id: "layout-bench".into(),
            kind: millivolt_shared::SessionKind::Queue,
            created_unix_s: 1,
            finished_unix_s: Some(10),
            status: SessionStatus::Completed,
            definition: BenchQueueDefinition {
                mode: BenchMode::Workload,
                profiles: vec![profile.clone()],
                runs_per_profile: 1,
                capture_s: None,
                workload: Default::default(),
                scene: Default::default(),
            },
            gpu_name: None,
            workload_adapter: None,
            results: vec![measured],
            analysis: Default::default(),
        }];
        v.stress.records = vec![StressRecord {
            context: None,
            app_version: None,
            workload_revision: None,
            schema_version: millivolt_shared::BENCH_SCHEMA_VERSION,
            id: "layout-stress".into(),
            created_unix_s: 1,
            finished_unix_s: Some(10),
            profile,
            minutes: 10,
            scene: Default::default(),
            status: StressStatus::Interrupted { detail: None },
            elapsed_s: 9,
            checks_passed: 1,
            gpu_name: None,
            workload_adapter: None,
            minutes_log: vec![],
            prior: PriorTuning::Stock,
            boot_time_unix_s: 0,
            started_unix_s: 1,
            prior_revision: None,
            last_owned_revision: None,
            ownership_lost: false,
            restore_status: Default::default(),
            baseline_driver_reset_unix_s: None,
        }];
        v.bench.presets_open = Some(true);
        v.stress.presets_open = Some(true);
        v.expanded_tune_run = Some(run.id.clone());
        v.tune_history = vec![run];
        cx.notify();
    });
    for mode in millivolt_shared::AppTheme::ALL {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            cx.simulate_scale_factor_change(scale);
            for (width, height) in [
                (900., 620.),
                (1050., 720.),
                (1280., 820.),
                (1920. / scale, 1040. / scale),
            ] {
                cx.simulate_resize(gpui::size(px(width), px(height)));
                for page in [
                    NavTab::Settings,
                    NavTab::Overlay,
                    NavTab::AutoTune,
                    NavTab::Tuning,
                    NavTab::Benchmark,
                    NavTab::StressTest,
                    NavTab::Components,
                ] {
                    view.update(cx, |v, cx| {
                        v.snapshot.settings.theme = mode;
                        v.snapshot.settings.accent =
                            millivolt_shared::AppAccent::ALL[((scale * 4.) as usize) % 3];
                        v.tune_history_open = page == NavTab::AutoTune;
                        v.snapshot.settings.results_view = if scale == 1.25 {
                            millivolt_shared::CollectionView::List
                        } else {
                            millivolt_shared::CollectionView::Cards
                        };
                        v.tab = page;
                        cx.notify();
                    });
                    cx.run_until_parked();
                    for selector in [
                        "overlay-switch",
                        "titlebar-undervolt",
                        "profile-button",
                        "selected-page",
                    ] {
                        let bounds = cx
                            .debug_bounds(selector)
                            .expect("visible navigation control");
                        assert!(
                            bounds.left() >= px(0.)
                                && bounds.top() >= px(0.)
                                && bounds.right() <= px(width + 1.)
                                && bounds.bottom() <= px(height + 1.)
                                && bounds.size.width > px(0.)
                                && bounds.size.height > px(0.),
                            "{selector} at {width} x {height}: {bounds:?}"
                        );
                    }
                    let overlay = cx.debug_bounds("overlay-switch").unwrap();
                    let undervolt = cx.debug_bounds("titlebar-undervolt").unwrap();
                    let profile = cx.debug_bounds("profile-button").unwrap();
                    assert!(
                        overlay.bottom() <= px(47.)
                            && undervolt.bottom() <= px(47.)
                            && profile.bottom() <= px(47.)
                            && profile.right() <= overlay.left()
                            && overlay.right() <= undervolt.left(),
                        "{width} {overlay:?} {undervolt:?} {profile:?}"
                    );
                    if page == NavTab::Overlay {
                        let screen = cx.debug_bounds("preview-screen").unwrap();
                        let side = cx.debug_bounds("preview-controls").unwrap();
                        let body = cx.debug_bounds("page-body").unwrap();
                        assert_eq!(screen.top(), side.top());
                        assert!(
                            screen.right() < side.left()
                                && (side.right() - body.right()).abs() <= px(1.),
                            "{screen:?} {side:?} {body:?}"
                        );
                    }
                    if page == NavTab::Components {
                        let app = cx.debug_bounds("app-update").unwrap();
                        let plugin = cx.debug_bounds("plugin-update").unwrap();
                        if width >= 1050. {
                            assert_eq!((app.top(), app.bottom()), (plugin.top(), plugin.bottom()));
                            assert!(app.right() < plugin.left());
                        } else {
                            assert!(app.bottom() <= plugin.top());
                        }
                    }
                    if page == NavTab::Settings {
                        let settings = cx.debug_bounds("selected-page").unwrap();
                        assert!(
                            settings.bottom() <= px(height - 35.),
                            "Settings at {height}: {settings:?}"
                        );
                    }
                    if page == NavTab::Settings && width >= 860. {
                        for (left, right) in [
                            ("settings-appearance", "settings-backup"),
                            ("settings-windows", "settings-help"),
                        ] {
                            let l = cx.debug_bounds(left).unwrap();
                            let r = cx.debug_bounds(right).unwrap();
                            assert_eq!((l.top(), l.bottom()), (r.top(), r.bottom()));
                            assert!((l.size.width - r.size.width).abs() <= px(1.));
                        }
                    }
                    if matches!(page, NavTab::Benchmark | NavTab::StressTest) {
                        let profile = cx.debug_bounds("picker-first").unwrap();
                        let gentle = cx.debug_bounds("picker-gentle").unwrap();
                        let max = cx.debug_bounds("picker-max").unwrap();
                        assert_eq!(gentle.top(), max.top());
                        assert!((gentle.size.width - max.size.width).abs() <= px(1.));
                        assert!((max.right() - profile.right()).abs() <= px(1.));
                        assert!(gentle.size.width >= px(67.), "{width}: {gentle:?}");
                    }
                    if width >= 1050. && matches!(page, NavTab::Benchmark | NavTab::StressTest) {
                        let mut sessions = Vec::new();
                        let mut records = Vec::new();
                        // Check populated and empty results, then restore both collections.
                        for _ in 0..2 {
                            let art = cx.debug_bounds("setup-art").unwrap();
                            let metrics = cx.debug_bounds("result-metrics").unwrap();
                            assert!(art.right() < metrics.left() && metrics.right() <= px(width));
                            assert!((art.size.width - metrics.size.width).abs() <= px(1.));
                            for (left, right) in [
                                ("setup-art", "result-metrics"),
                                ("profile-picker", "comparison-chart"),
                                ("test-options", "run-history"),
                            ] {
                                let l = cx.debug_bounds(left).unwrap();
                                let r = cx.debug_bounds(right).unwrap();
                                assert_eq!((l.left(), l.right()), (art.left(), art.right()));
                                assert_eq!(
                                    (r.left(), r.right()),
                                    (metrics.left(), metrics.right())
                                );
                                assert_eq!(
                                    (l.top(), l.bottom()),
                                    (r.top(), r.bottom()),
                                    "{left} and {right} at {width}"
                                );
                            }
                            view.update(cx, |v, cx| {
                                std::mem::swap(&mut sessions, &mut v.bench.sessions);
                                std::mem::swap(&mut records, &mut v.stress.records);
                                cx.notify();
                            });
                            cx.run_until_parked();
                        }
                    }
                    if page == NavTab::AutoTune {
                        view.update(cx, |v, cx| {
                            v.tune_history_open = false;
                            cx.notify();
                        });
                        cx.run_until_parked();
                        let steps = cx.debug_bounds("tune-steps").unwrap();
                        let goals = cx.debug_bounds("tune-goals").unwrap();
                        if width >= 1050. {
                            assert_eq!(steps.top(), goals.top());
                            assert!(steps.right() < goals.left());
                            assert!(
                                (steps.bottom() - goals.bottom()).abs() <= px(3.),
                                "{steps:?} {goals:?}"
                            );
                        } else {
                            assert!(steps.bottom() <= goals.top());
                        }
                    }
                    if page == NavTab::Tuning {
                        let before = cx.debug_bounds("preset-column").unwrap();
                        let profiles = cx.debug_bounds("profile-column").unwrap();
                        assert_eq!(profiles.left() >= before.right(), width >= 1050.);
                        let original =
                            view.read_with(cx, |v, _| v.snapshot.settings.custom_profiles.clone());
                        for count in [1, 2, 4, 3] {
                            view.update(cx, |v, cx| {
                                let profiles = &mut v.snapshot.settings.custom_profiles;
                                *profiles = original.iter().take(count).cloned().collect();
                                if count == 4 {
                                    let mut fourth = original[0].clone();
                                    fourth.id = millivolt_shared::ProfileId::new("fourth").unwrap();
                                    profiles.push(fourth);
                                }
                                cx.notify();
                            });
                            cx.run_until_parked();
                            let viewport = cx.debug_bounds("saved-profiles").unwrap();
                            let improve = cx.debug_bounds("first-improve").unwrap();
                            assert!(
                                (viewport.right() - improve.right() - px(12.)).abs() <= px(1.),
                                "{improve:?} in {viewport:?}"
                            );
                            if width >= 1050. {
                                let preset = cx.debug_bounds("first-preset").unwrap();
                                assert!(
                                    (preset.top() - viewport.top()).abs() <= px(1.),
                                    "{width}: {preset:?} {viewport:?}"
                                );
                            }
                            let overflow =
                                view.read_with(cx, |v, _| v.profile_scroll.max_offset().y);
                            assert_eq!(
                                overflow > px(1.),
                                count > 3,
                                "{count} at {width}: {overflow:?}"
                            );
                            assert!(
                                (viewport.size.height - px((count.min(3) * 128 - 8) as f32)).abs()
                                    <= px(1.),
                                "{count} at {width}: {viewport:?}"
                            );
                        }
                        view.update(cx, |v, cx| v.open_custom_form(None, cx));
                        cx.run_until_parked();
                        let after = cx.debug_bounds("preset-column").unwrap();
                        assert_eq!(before.size.width, after.size.width);
                        if width >= 1050. {
                            assert_eq!(before.origin, after.origin);
                        }
                        view.update(cx, |v, cx| {
                            v.custom_form = None;
                            v.panel = Some(Panel::Favorites);
                            cx.notify();
                        });
                        cx.run_until_parked();
                        let panel = cx.debug_bounds("favorites-panel").unwrap();
                        assert!(panel.top() >= px(47.) && panel.left() >= px(0.));
                        let button = cx.debug_bounds("profile-button").unwrap();
                        assert!((panel.right() - button.right()).abs() <= px(1.));
                        view.update(cx, |v, cx| {
                            v.editing_favorites = true;
                            cx.notify();
                        });
                        cx.run_until_parked();
                        let panel = cx.debug_bounds("favorites-panel").unwrap();
                        let picker = cx.debug_bounds("favorite-picker").unwrap();
                        assert!(picker.left() >= panel.left() && picker.right() <= panel.right());
                        assert!(picker.size.height > px(0.) && panel.bottom() <= px(height));
                        view.update(cx, |v, cx| {
                            v.editing_favorites = false;
                            v.panel = Some(Panel::Trend);
                            cx.notify();
                        });
                        cx.run_until_parked();
                        let trend = cx.debug_bounds("trend-panel").unwrap();
                        let temp = cx.debug_bounds("footer-temp").unwrap();
                        let power = cx.debug_bounds("footer-power").unwrap();
                        assert!(trend.top() > px(44.) && trend.bottom() < temp.top());
                        // The graph ends where the Power reading does.
                        assert!(
                            (trend.right() - power.right()).abs() <= px(1.),
                            "{width}: {trend:?} {power:?}"
                        );
                        assert!(
                            temp.left() > px(0.)
                                && temp.right() < power.left()
                                && power.right() < px(width)
                        );
                        view.update(cx, |v, cx| {
                            v.panel = None;
                            cx.notify();
                        });
                        cx.run_until_parked();
                    }
                    let scroll = cx
                        .debug_bounds("page-scroll")
                        .expect("visible page viewport");
                    let body = cx.debug_bounds("page-body").expect("rendered page");
                    assert!(
                        scroll.size.height > px(0.)
                            && body.size.height > px(0.)
                            && body.size.width > px(0.)
                            && body.left() >= scroll.left() - px(1.)
                            && body.right() <= scroll.right() + px(1.)
                            && scroll.right() <= px(width + 1.)
                            && scroll.bottom() <= px(height + 1.),
                        "{page:?} at {width} x {height}, {scale} scale: {scroll:?} {body:?}"
                    );
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(all(test, debug_assertions))]
#[gpui::test]
fn favorites_and_footer_popovers(cx: &mut gpui::TestAppContext) {
    use millivolt_desktop_core::{
        core::AppCoreConfig, service_bridge::MockServiceBridge, storage::DesktopPaths,
    };
    let root = std::env::temp_dir().join(format!("millivolt-picker-{}", std::process::id()));
    let core = AppCore::with_service(
        AppCoreConfig::headless_test(DesktopPaths::from_root(root.clone())),
        Arc::new(MockServiceBridge::new()),
    );
    core.refresh_service_state(false);
    let (view, cx) = cx.add_window_view(move |window, cx| MainView::new(core, false, window, cx));
    cx.run_until_parked();
    cx.simulate_resize(gpui::size(px(1050.), px(720.)));
    cx.run_until_parked();
    for (selector, expected) in [
        ("profile-button", 0),
        ("profile-button", 0),
        ("profile-button", 0),
        ("edit-favorites", 0),
        ("first-choice", 1),
        ("edit-favorites", 1),
        ("edit-favorites", 0),
        ("first-choice", 0),
    ] {
        let bounds = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
        if expected == 1 && selector == "edit-favorites" {
            assert!(cx.debug_bounds("favorite-card").is_some());
        }
        if selector == "first-choice" {
            let count = view.read_with(cx, |v, _| {
                v.snapshot
                    .settings
                    .favorite_profiles
                    .iter()
                    .flatten()
                    .count()
            });
            assert_eq!(count, expected);
        }
    }
    for (selector, metric) in [
        ("footer-temp", Some(TrendMetric::Temperature)),
        ("footer-power", Some(TrendMetric::Power)),
        ("footer-power", None),
    ] {
        let bounds = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
        let actual = view.read_with(cx, |v, _| {
            (v.panel == Some(Panel::Trend)).then_some(v.trend_metric)
        });
        assert_eq!(actual, metric);
        assert!(cx.debug_bounds("favorites-panel").is_none());
        if metric.is_some() {
            let graph = cx.debug_bounds("trend-panel").unwrap();
            assert!(graph.bottom() < bounds.top() && graph.size.height > px(40.));
        }
    }
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(all(test, debug_assertions))]
#[gpui::test]
fn running_tests_show_both_graphs(cx: &mut gpui::TestAppContext) {
    use millivolt_desktop_core::{
        core::AppCoreConfig, service_bridge::MockServiceBridge, storage::DesktopPaths,
    };
    use millivolt_shared::SessionKind;
    let root = std::env::temp_dir().join(format!("millivolt-live-{}", std::process::id()));
    let core = AppCore::with_service(
        AppCoreConfig::headless_test(DesktopPaths::from_root(root.clone())),
        Arc::new(MockServiceBridge::new()),
    );
    core.refresh_service_state(false);
    let (view, cx) = cx.add_window_view(move |window, cx| MainView::new(core, false, window, cx));
    for (page, kind) in [
        (NavTab::Benchmark, SessionKind::Queue),
        (NavTab::StressTest, SessionKind::StressTest),
    ] {
        for width in [900., 1280.] {
            cx.simulate_resize(gpui::size(px(width), px(820.)));
            view.update(cx, |v, cx| {
                v.tab = page;
                v.snapshot.bench.running = true;
                v.snapshot.bench.kind = kind;
                cx.notify();
            });
            cx.run_until_parked();
            let row = cx.debug_bounds("live-readings").unwrap();
            let temp = cx.debug_bounds("live-temp").unwrap();
            let power = cx.debug_bounds("live-power").unwrap();
            let extra = cx.debug_bounds("live-extra").unwrap();
            assert_eq!((temp.top(), temp.top()), (power.top(), extra.top()));
            assert!((temp.size.width - power.size.width).abs() <= px(1.));
            assert!(temp.size.width >= px(200.), "{width}: {temp:?}");
            assert!(
                temp.right() < power.left()
                    && power.right() < extra.left()
                    && extra.right() <= row.right() + px(1.)
                    && row.right() < px(width),
                "{width}: {temp:?} {power:?} {extra:?}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(all(test, debug_assertions))]
#[gpui::test]
fn pickers_profiles_and_everyday_buttons_follow_the_state(cx: &mut gpui::TestAppContext) {
    use millivolt_desktop_core::{
        core::AppCoreConfig, service_bridge::MockServiceBridge, storage::DesktopPaths,
    };
    let root = std::env::temp_dir().join(format!("millivolt-state-{}", std::process::id()));
    let core = AppCore::with_service(
        AppCoreConfig::headless_test(DesktopPaths::from_root(root.clone())),
        Arc::new(MockServiceBridge::new()),
    );
    core.refresh_service_state(false);
    let (view, cx) = cx.add_window_view(move |window, cx| MainView::new(core, false, window, cx));

    // A click on the picker opens it, and the next one closes it. So does a click elsewhere.
    cx.simulate_resize(gpui::size(px(1280.), px(2400.)));
    view.update(cx, |v, cx| {
        v.switch_tab(NavTab::Overlay, cx);
        v.overlay_advanced = true;
        cx.notify();
    });
    cx.run_until_parked();
    let picker = cx.debug_bounds("select-trigger").unwrap().center();
    let outside = gpui::point(picker.x, picker.y - px(60.));
    for (at, open) in [
        (picker, true),
        (picker, false),
        (picker, true),
        (outside, false),
    ] {
        cx.simulate_mouse_down(at, gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        cx.simulate_mouse_up(at, gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.display_menu_open), open);
    }

    view.update(cx, |v, cx| {
        // A profile that no longer exists leaves the benchmark selection.
        let known = ProfileId::new(v.snapshot.vetted_presets[0].id.clone()).unwrap();
        v.bench.selected = vec![ProfileId::new("deleted").unwrap(), known.clone()];
        v.refresh(cx);
        assert_eq!(v.bench.selected, vec![known]);

        assert!(v.can_set_everyday());
        v.snapshot.bench.running = true;
        assert!(!v.can_set_everyday());
        v.snapshot.bench.running = false;
        v.snapshot.service_state.as_mut().unwrap().safety =
            millivolt_shared::SafetyState::SafeMode {
                reason: millivolt_shared::SafeModeReason::Manual,
                profile: None,
            };
        assert!(!v.can_set_everyday());
        assert!(v.render_safe_mode_panel(cx).is_some());
        // The last known Safe Mode says nothing once the service is gone.
        v.snapshot.service_connected = false;
        assert!(v.render_safe_mode_panel(cx).is_none());
    });
    let _ = std::fs::remove_dir_all(root);
}
