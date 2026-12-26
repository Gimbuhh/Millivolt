//! A draft stays separate from the active profile and from the catalog.
use super::*;
use crate::{
    trace::{HeroCurve, curve_bounds, curve_canvas},
    view::NavTab,
};
use gpui::{Bounds, MouseDownEvent, MouseMoveEvent, Pixels, Point, canvas};
use millivolt_shared::{ReferenceCurveDocument, adaptive, validate_profile};
use std::{cell::Cell, rc::Rc, sync::Arc};

pub(super) enum FocusSource {
    Preset(PresetId),
    Copy(TuningProfile),
}

type Values = [String; 3];
pub(crate) struct FocusCurve {
    reference: ReferenceCurveDocument,
    limit: i32,
    name: Entity<TextField>,
    fields: [Entity<TextField>; 3],
    initial: Values,
    current: Values,
    undo: Vec<Values>,
    redo: Vec<Values>,
    inspect: Option<u32>,
    dragging: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

fn proposal(
    r: &ReferenceCurveDocument,
    id: &str,
    name: &str,
    v: &Values,
    limit: i32,
) -> Result<(TuningProfile, HeroCurve), String> {
    let offset = v[2]
        .parse::<i32>()
        .ok()
        .filter(|n| (0..=limit).contains(n))
        .ok_or_else(|| format!("Enter a whole memory offset from 0 to {limit} MHz."))?;
    let mut profile = build_custom_profile(
        id,
        name,
        &v[0],
        &v[1],
        if offset == 0 {
            MemMode::Stock
        } else {
            MemMode::OffsetMhz
        },
        &v[2],
    )?;
    let CurveSpec::Custom {
        max_mv: mv,
        mhz_at_max: Some(mhz),
    } = profile.curve
    else {
        return Err("Enter the clock at the cap.".into());
    };
    profile.curve = adaptive::request(r, mv, mhz).map_err(|e| e.to_string())?;
    validate_profile(&profile, Some(r)).map_err(|e| e.to_string())?;
    let doc = adaptive::generate(r, &profile).map_err(|e| e.to_string())?;
    Ok((
        profile,
        HeroCurve {
            stock: r.curve.iter().map(|p| (p.mv, p.mhz)).collect(),
            active: doc
                .curve
                .iter()
                .filter_map(|p| Some((p.mv, p.mhz?)))
                .collect(),
            cap: Some((mv, Some(mhz))),
            accent: cyan(),
        },
    ))
}

impl FocusCurve {
    fn read(&self, cx: &Context<MainView>) -> Values {
        std::array::from_fn(|i| self.fields[i].read(cx).text().to_owned())
    }
    fn remember(&mut self, v: Values) {
        if v == self.current {
            return;
        }
        if !self.dragging {
            if self.undo.len() >= 100 {
                self.undo.remove(0);
            }
            self.undo.push(self.current.clone());
            self.redo.clear();
        }
        self.current = v;
    }
    fn set(&mut self, v: Values, cx: &mut Context<MainView>) {
        self.current = v;
        for (f, s) in self.fields.iter().zip(&self.current) {
            if f.read(cx).text() != s {
                f.update(cx, |field, cx| field.set_text(s, cx));
            }
        }
        cx.notify();
    }
    fn change(&mut self, v: Values, cx: &mut Context<MainView>) {
        self.remember(v.clone());
        self.set(v, cx);
    }
    fn pointer(
        &mut self,
        pos: Point<Pixels>,
        axis: (u32, u32, u32, u32),
        drag: bool,
        cx: &mut Context<MainView>,
    ) {
        let b = self.bounds.get();
        let x = (f32::from(pos.x - b.origin.x) - 4.) / (f32::from(b.size.width) - 8.).max(1.);
        let y = (f32::from(pos.y - b.origin.y) - 6.) / (f32::from(b.size.height) - 24.).max(1.);
        let (lo, hi, min, max) = axis;
        let mv = lo + ((hi - lo) as f32 * x.clamp(0., 1.)).round() as u32;
        let clock = max - ((max - min) as f32 * y.clamp(0., 1.)).round() as u32;
        let Some(p) = self
            .reference
            .curve
            .iter()
            .min_by_key(|p| p.mv.abs_diff(mv))
        else {
            return;
        };
        self.inspect = Some(p.mv);
        if drag {
            let mut v = self.read(cx);
            v[0] = p.mv.to_string();
            if let Some(bin) = self
                .reference
                .curve
                .iter()
                .min_by_key(|p| p.mhz.abs_diff(clock))
            {
                v[1] = bin.mhz.to_string();
            }
            self.change(v, cx);
        }
        cx.notify();
    }
}

fn note(s: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(c(muted()))
        .child(s.into())
}
fn bar() -> Div {
    div().flex().flex_wrap().items_center().gap(px(8.))
}
fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .rounded_lg()
        .bg(card_bg())
        .border_1()
        .border_color(line())
        .p(px(14.))
}

impl MainView {
    pub(super) fn focus_entry(&self, cx: &mut Context<Self>) -> Div {
        let family = self.active_family();
        let Some(p) = find_preset(
            &self.snapshot.vetted_presets,
            &family,
            self.goal.unwrap_or(PresetGoal::PowerCutSamePerf),
            self.strength,
        ) else {
            return note("Select a card family under Advanced to open Focus.");
        };
        let Ok(id) = PresetId::new(p.id.clone()) else {
            return div();
        };
        let name = format!("Adaptive {}", human_preset_name(p));
        let preview = self.snapshot.reference_curve.as_ref().and_then(|r| {
            let (mv, mhz) = adaptive::preset_target(r, &id).ok()?;
            proposal(
                r,
                "preview",
                &name,
                &[mv.to_string(), mhz.to_string(), "0".into()],
                0,
            )
            .ok()
        });
        let mut row = bar().mt(px(12.));
        if let Some((_, data)) = preview {
            let (mv, mhz) = data.cap.unwrap();
            row = row
                .child(
                    div()
                        .w(px(144.))
                        .h(px(58.))
                        .child(curve_canvas(data).size_full()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(name.clone())
                        .child(note(format!(
                            "Estimate  {mv} mV / {} MHz, Stock memory",
                            mhz.unwrap()
                        ))),
                );
        } else {
            row = row.child(note(
                "Focus needs a compatible Stock curve. Capture one under Advanced.",
            ));
        }
        row.child(button_sm(
            "focus-open",
            "Focus curve editor",
            Btn::Secondary,
            self.busy.is_none() && self.snapshot.service_connected && !self.snapshot.bench.running,
            cx.listener(move |this, _, _, cx| {
                this.open_focus(FocusSource::Preset(id.clone()), name.clone(), cx)
            }),
        ))
    }

    pub(super) fn open_focus(&mut self, source: FocusSource, name: String, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("focus");
        let core = Arc::clone(&self.core);
        let task = cx.background_spawn(async move { core.focus_device() });
        cx.spawn(async move |this, cx| {
            let device = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                cx.notify();
                if this.tab != NavTab::Tuning {
                    return;
                }
                let (reference, limit) = match device {
                    Ok(d) => d,
                    Err(e) => {
                        this.toast_error = Some(e);
                        return;
                    }
                };
                let initial = match source {
                    FocusSource::Preset(id) => match adaptive::preset_target(&reference, &id) {
                        Ok((mv, mhz)) => [mv.to_string(), mhz.to_string(), "0".into()],
                        Err(e) => {
                            this.toast_error = Some(e.to_string());
                            return;
                        }
                    },
                    FocusSource::Copy(p) => {
                        // A profile from another capture opens at its rebuilt target.
                        let p = if adaptive::made_from(&reference, &p) {
                            p
                        } else {
                            match adaptive::rebuild(&reference, &p) {
                                Ok(p) => p,
                                Err(err) => {
                                    this.toast_error = Some(err.to_string());
                                    return;
                                }
                            }
                        };
                        if let Err(err) = adaptive::generate(&reference, &p) {
                            this.toast_error = Some(err.to_string());
                            return;
                        }
                        let CurveSpec::AdaptiveV1 {
                            max_mv, mhz_at_max, ..
                        } = p.curve
                        else {
                            return;
                        };
                        let offset = match p.memory {
                            MemorySpec::OffsetMhz(n) => n,
                            _ => 0,
                        };
                        [
                            max_mv.to_string(),
                            mhz_at_max.to_string(),
                            offset.to_string(),
                        ]
                    }
                };
                this.refresh(cx);
                let fields = std::array::from_fn(|i| {
                    cx.new(|cx| {
                        TextField::new(cx, &initial[i], "")
                            .digits(4)
                            .suffix(if i == 0 { "mV" } else { "MHz" })
                    })
                });
                let name = cx.new(|cx| TextField::new(cx, &name, "Profile name").max_chars(48));
                let subscriptions = fields
                    .iter()
                    .chain([&name])
                    .map(|f| {
                        cx.observe(f, |this, _, cx| {
                            if let Some(editor) = &mut this.focus_curve {
                                editor.remember(editor.read(cx));
                                cx.notify();
                            }
                        })
                    })
                    .collect();
                this.focus_curve = Some(FocusCurve {
                    reference,
                    limit,
                    name,
                    fields,
                    current: initial.clone(),
                    initial,
                    undo: vec![],
                    redo: vec![],
                    dragging: false,
                    inspect: None,
                    bounds: Default::default(),
                    _subscriptions: subscriptions,
                });
                this.scroll_tab_to_top(NavTab::Tuning);
            });
        })
        .detach();
    }

    fn focus_profile(
        &self,
        editor: &FocusCurve,
        cx: &Context<Self>,
    ) -> Result<(TuningProfile, HeroCurve), String> {
        let s = &self.snapshot;
        if s.reference_curve.as_ref() != Some(&editor.reference) {
            return Err("The reference changed. Reopen Focus.".into());
        }
        let name = editor.name.read(cx).text();
        let taken = taken_profile_ids(&s.settings, s.service_state.as_ref());
        let id = profile_id_from_name(name, |id| taken.contains(id));
        proposal(&editor.reference, &id, name, &editor.read(cx), editor.limit)
    }

    fn finish_focus(&mut self, mode: Option<ApplyMode>, cx: &mut Context<Self>) {
        let Some(editor) = &self.focus_curve else {
            return;
        };
        let Ok((profile, _)) = self.focus_profile(editor, cx) else {
            return;
        };
        if let Some(mode) = mode {
            self.apply(profile, mode, cx);
        } else {
            match self.core.save_custom_profile(profile) {
                Ok(_) => {
                    self.focus_curve = None;
                    self.refresh(cx);
                    self.show_notice("Saved to Custom profiles", cx);
                }
                Err(e) => {
                    self.toast_error = Some(e);
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn render_focus(&self, e: &FocusCurve, cx: &mut Context<Self>) -> Div {
        let result = self.focus_profile(e, cx);
        let valid = result.is_ok();
        let data = result
            .as_ref()
            .map(|(_, d)| d.clone())
            .unwrap_or_else(|_| HeroCurve {
                stock: e.reference.curve.iter().map(|p| (p.mv, p.mhz)).collect(),
                active: vec![],
                cap: None,
                accent: SLATE,
            });
        let (lo, hi, min, max) = curve_bounds(&data);
        let axis = (lo, hi, min, max);
        let inspect = e
            .inspect
            .and_then(|mv| {
                let (_, stock) = data.stock.iter().find(|p| p.0 == mv)?;
                let target = data
                    .active
                    .iter()
                    .find(|p| p.0 == mv)
                    .map_or(String::new(), |p| format!("    Proposed {} MHz", p.1));
                Some(format!("{mv} mV    Stock {stock} MHz{target}"))
            })
            .unwrap_or_else(|| "Move over the curve to inspect a point.".into());
        let bounds = e.bounds.clone();
        let chart = div()
            .relative()
            .h(px(230.))
            .w_full()
            .cursor_crosshair()
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(curve_canvas(data).size_full())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if let Some(e) = &mut this.focus_curve {
                        e.pointer(ev.position, axis, true, cx);
                        e.dragging = true;
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if let Some(e) = &mut this.focus_curve {
                    e.dragging &= ev.pressed_button == Some(gpui::MouseButton::Left);
                    e.pointer(ev.position, axis, e.dragging, cx);
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(e) = &mut this.focus_curve {
                        e.dragging = false;
                    }
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(e) = &mut this.focus_curve {
                        e.dragging = false;
                    }
                }),
            );
        let header = bar()
            .child(button_sm(
                "focus-cancel",
                "Back to presets",
                Btn::Secondary,
                true,
                cx.listener(|this, _, _, cx| {
                    this.focus_curve = None;
                    cx.notify();
                }),
            ))
            .child(button_sm(
                "focus-undo",
                "Undo",
                Btn::Secondary,
                !e.undo.is_empty(),
                cx.listener(|this, _, _, cx| {
                    if let Some(e) = &mut this.focus_curve
                        && let Some(v) = e.undo.pop()
                    {
                        e.redo.push(e.current.clone());
                        e.set(v, cx);
                    }
                }),
            ))
            .child(button_sm(
                "focus-redo",
                "Redo",
                Btn::Secondary,
                !e.redo.is_empty(),
                cx.listener(|this, _, _, cx| {
                    if let Some(e) = &mut this.focus_curve
                        && let Some(v) = e.redo.pop()
                    {
                        e.undo.push(e.current.clone());
                        e.set(v, cx);
                    }
                }),
            ))
            .child(button_sm(
                "focus-reset",
                "Reset",
                Btn::Secondary,
                true,
                cx.listener(|this, _, _, cx| {
                    if let Some(e) = &mut this.focus_curve {
                        e.change(e.initial.clone(), cx);
                    }
                }),
            ));
        let mut controls = bar();
        for (i, label) in ["Voltage cap", "Clock at cap", "Memory offset"]
            .into_iter()
            .enumerate()
        {
            let step = |up: bool, cx: &mut Context<Self>| {
                button_sm(
                    SharedString::from(format!("focus-step-{i}-{up}")),
                    if up { "+" } else { "-" },
                    Btn::Secondary,
                    true,
                    cx.listener(move |this, _, _, cx| {
                        let Some(e) = &mut this.focus_curve else {
                            return;
                        };
                        let mut v = e.read(cx);
                        let old = v[i].parse::<i32>().unwrap_or(0);
                        let next = if i == 2 {
                            (old + if up { 50 } else { -50 }).clamp(0, e.limit)
                        } else {
                            e.reference
                                .curve
                                .iter()
                                .map(|p| if i == 0 { p.mv as i32 } else { p.mhz as i32 })
                                .filter(|&n| if up { n > old } else { n < old })
                                .min_by_key(|n| n.abs_diff(old))
                                .unwrap_or(old)
                        };
                        v[i] = next.to_string();
                        e.change(v, cx);
                    }),
                )
            };
            controls = controls.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(note(label))
                    .child(
                        bar()
                            .child(step(false, cx))
                            .child(div().w(px(100.)).child(e.fields[i].clone()))
                            .child(step(true, cx)),
                    ),
            );
        }
        let s = &self.snapshot;
        let ready = valid
            && self.busy.is_none()
            && s.service_connected
            && !s.bench.running
            && s.service_state.as_ref().is_some_and(|v| {
                v.safety == SafetyState::Normal
                    && !v.pending_reboot
                    && v.storage == StorageHealth::Healthy
                    && !millivolt_shared::components::blocks_gpu_tests(
                        v.component_activity.as_ref(),
                    )
            });
        let status = match (s.active_cap_mv, s.active_cap_mhz) {
            (Some(mv), Some(mhz)) if s.service_connected => {
                format!("Applied cap   {mv} mV / {mhz} MHz")
            }
            _ if s.service_connected
                && s.service_state
                    .as_ref()
                    .is_some_and(|v| v.active_tuning == ActiveTuningState::Stock) =>
            {
                "Applied   Stock".into()
            }
            _ => "Applied cap unavailable".into(),
        };
        let feedback = match result {
            Ok((p, _)) => div()
                .text_color(c(cyan()))
                .child(format!("Requested   {}", profile_subtitle(&p))),
            Err(msg) => error_line(msg),
        };
        let range = &e.reference.curve;
        let bounds = format!(
            "Stock range   {lo} to {hi} mV, {} to {} MHz. Memory offset   0 to {} MHz.",
            range[0].mhz,
            range[range.len() - 1].mhz,
            e.limit
        );
        let actions = bar()
            .child(button(
                "focus-save",
                "Save as copy",
                Btn::Primary,
                valid && self.busy.is_none(),
                cx.listener(|this, _, _, cx| this.finish_focus(None, cx)),
            ))
            .child(button(
                "focus-test",
                "Try until reboot",
                Btn::Secondary,
                ready,
                cx.listener(|this, _, _, cx| this.finish_focus(Some(ApplyMode::Session), cx)),
            ))
            .child(button(
                "focus-daily",
                "Use every day",
                Btn::Secondary,
                ready,
                cx.listener(|this, _, _, cx| this.finish_focus(Some(ApplyMode::Daily), cx)),
            ));
        let legend = bar()
            .child(note("Factory curve"))
            .child(div().text_color(c(cyan())).child("Adaptive preview"))
            .child(note(status));
        let guide = "Choose a supported voltage, then raise the clock one bin at a time. Leave memory at zero while testing the core.";
        let warning = "A valid curve can still be unstable. Save your work before testing. Use every day applies the draft now and saves it for sign-in.";
        let form = panel()
            .child(controls)
            .child(note(guide))
            .child(
                bar()
                    .child(note("Profile name"))
                    .child(div().w(px(265.)).child(e.name.clone())),
            )
            .child(feedback)
            .child(note(warning))
            .child(actions);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(header)
            .child(page_header("Focus curve editor"))
            .children(self.render_tuning_banners(cx))
            .child(note(
                "Drag on the chart or enter values. Reset and Back only affect the draft.",
            ))
            .child(
                panel()
                    .child(legend)
                    .child(chart)
                    .child(note(inspect))
                    .child(note(bounds)),
            )
            .child(form)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focus_preview_uses_exact_service_points_and_rejects_bad_inputs() {
        let mut r = ReferenceCurveDocument {
            doc_type: None,
            format_version: None,
            app_version: None,
            saved_at: None,
            gpu_name: Some("test".into()),
            gpu_pci_ids: Some("ids".into()),
            temp_c: None,
            curve: vec![],
        };
        r.curve = (0..=100)
            .map(|i| millivolt_shared::StockCurvePoint {
                mv: 500 + i * 6,
                mhz: 180 + i * 30,
            })
            .collect();
        let draft = |mv: &str, mhz: &str, mem: &str| {
            proposal(&r, "new", "New", &[mv.into(), mhz.into(), mem.into()], 1500)
        };
        for (mv, mhz, mem) in [
            ("951", "2700", "0"),
            ("950", "2701", "0"),
            ("950", "", "0"),
            ("950", "2700", "1501"),
            ("950", "2700", "1.5"),
        ] {
            assert!(draft(mv, mhz, mem).is_err());
        }
        let (p, preview) = draft("950", "2700", "1500").unwrap();
        assert_eq!(preview.cap, Some((950, Some(2700))));
        let expected = adaptive::generate(&r, &p).unwrap();
        assert_eq!(
            preview.active,
            expected
                .curve
                .iter()
                .map(|q| (q.mv, q.mhz.unwrap()))
                .collect::<Vec<_>>()
        );
        assert_eq!(expected.memory_offset, 1500);
        r.gpu_name = Some("other".into());
        assert!(validate_profile(&p, Some(&r)).is_err());
    }
}
