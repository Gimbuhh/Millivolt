//! Saving Auto-tune results as favorites, and exporting and importing saved profiles, so a
//! user can keep a copy anywhere they like (a cloud folder, a USB stick).
//!
//! An imported file is untrusted input: its size and shape are checked, every profile goes
//! through the shared bounds check, and nothing already saved is replaced.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use millivolt_shared::{
    ActiveTuningState, AppSettings, AppTheme, CollectionView, CurveSpec, HotkeyAction,
    HotkeyConfig, ImportedPass, MAX_FAVORITE_PROFILES, MAX_IGNORED_GAME_EXES, OverlayLayout,
    OverlayShortcut, ProfileId, ReferenceCurveDocument, ServiceState, StressRecord, StressStatus,
    TuningProfile, built_in_overlay_presets, list_presets, normalize_game_exe, validate_profile,
};
use serde::{Deserialize, Serialize};

use super::bench::{AutoTuneDecision, AutoTuneRecommendation, AutoTuneRecord, AutoTuneState};
use super::{AppCore, MutableState};

const FORMAT: &str = "millivolt-profiles";
const VERSION: u32 = 2;
/// Far above any real file (a profile is a few hundred bytes).
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_PROFILES: usize = 500;
const NOT_A_PROFILE_FILE: &str = "This isn't a Millivolt profile file, or it is damaged.";
/// Imported settings are checked against this card's own Stock curve before they are applied.
const NEEDS_REFERENCE: &str = "Imported settings are checked against this card's Stock curve, which isn't saved yet. Choose Capture under Advanced > Stock reference while the card is idle and cool. A stress test also saves it.";

/// Imported settings without a full stress-test pass on this card.
const NEEDS_STRESS_PASS: &str = "Imported settings need a full stress test on this card before you use them every day. Run one on the Stress test page.";

/// Adaptive (Focus) profiles need the Stock curve before anything can be applied.
const ADAPTIVE_NEEDS_REFERENCE: &str = "This adaptive profile needs this card's Stock curve, which isn't saved yet. Choose Capture under Advanced > Stock reference while the card is idle and cool.";

/// An adaptive (Focus) profile only fits the exact Stock curve it was made from.
const NEEDS_REBUILD: &str = "This profile was made from another Stock curve than the one saved now. Choose Rebuild on it under Custom profiles, run a stress test, then choose Every day again.";

fn is_adaptive(p: &TuningProfile) -> bool {
    matches!(p.curve, CurveSpec::AdaptiveV1 { .. })
}

/// `millivolt-profiles.json`: the saved custom profiles and the favorite slots.
#[derive(Debug, Serialize, Deserialize)]
struct ProfileFile {
    #[serde(default)]
    revisions: Vec<TuningProfile>,
    #[serde(default)]
    runs: Vec<AutoTuneRecord>,
    format: String,
    version: u32,
    /// The card the profiles were made on, so an import on another card can say so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gpu: Option<String>,
    profiles: Vec<TuningProfile>,
    /// Favorite slots in order (Favorite 1, 2, 3). They may name a vetted preset or Stock.
    #[serde(default)]
    favorites: Vec<Option<ProfileId>>,
    /// App preferences, in a settings backup only (a plain profile export leaves them out).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preferences: Option<Preferences>,
    /// A random value made for each file, so [`CardPass`] card keys match only the card that
    /// made them and can't link one file to another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    card_salt: Option<String>,
    /// Full local stress-test passes of the profiles in this file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    passes: Vec<CardPass>,
}

/// A profile whose latest completed stress test on the exporting card was a full pass.
/// Importing it on the same card counts as a local pass, whatever the driver (Millivolt keeps
/// using its own profiles after a driver update too); on any other card it is ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct CardPass {
    /// [`millivolt_shared::tuning_fingerprint`] of the settings that passed.
    settings: String,
    /// [`card_key`] of the card it passed on.
    card: String,
    /// When the test ran, so a newer failure on the importing PC wins (v1.2.4; 0 before that).
    #[serde(default)]
    passed_unix_s: u64,
}

/// The passes in a file that count on this card, by settings: the pass to keep, or `None` when
/// this PC already has as good a record of its own.
type VerifiedPasses = HashMap<String, Option<ImportedPass>>;

const SALT_HEX_LEN: usize = 64;

/// The card's identity hash mixed with the file's salt.
fn card_key(salt: &str, gpu_hash: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(format!("{salt}:{gpu_hash}")))
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn new_card_salt() -> Option<String> {
    let mut bytes = [0u8; SALT_HEX_LEN / 2];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// What the newest completed stress test of some settings on one card says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StressEvidence {
    /// It was a full pass.
    pub passed: bool,
    /// When it ran; 0 when an older export didn't record it.
    pub at_unix_s: u64,
    /// It came with an imported file instead of from a test on this Windows installation.
    pub imported: bool,
}

/// The newest completed stress test of `p`'s settings on the card with `gpu_hash`, with any
/// driver: a local record or a pass from an imported file. The newest one counts, so a failure
/// after a pass overrides it; stopped tests are ignored.
pub fn stress_evidence(
    records: &[StressRecord],
    imported: &[ImportedPass],
    p: &TuningProfile,
    gpu_hash: &str,
) -> Option<StressEvidence> {
    let local = records
        .iter()
        .filter(|r| {
            same_settings(&r.profile, p)
                // Only mock mode has no hash; it uses an empty one.
                && r.context
                    .as_ref()
                    .is_some_and(|c| c.gpu_hash.as_deref().unwrap_or_default() == gpu_hash)
                && (r.full_pass() || matches!(r.status, StressStatus::Failed { .. }))
        })
        .max_by_key(|r| r.created_unix_s)
        .map(|r| StressEvidence {
            passed: r.full_pass(),
            at_unix_s: r.created_unix_s,
            imported: false,
        });
    let key = millivolt_shared::tuning_fingerprint(p);
    let from_file = imported
        .iter()
        .filter(|pass| pass.settings == key && pass.gpu_hash == gpu_hash)
        .max_by_key(|pass| pass.passed_unix_s)
        .map(|pass| StressEvidence {
            passed: true,
            at_unix_s: pass.passed_unix_s,
            imported: true,
        });
    match (local, from_file) {
        // This PC's own record wins a tie.
        (Some(l), Some(f)) if f.at_unix_s > l.at_unix_s => Some(f),
        (Some(l), _) => Some(l),
        (None, f) => f,
    }
}

const MAX_BACKUP_LAYOUTS: usize = 64;

/// The app preferences a settings backup carries. It never carries automatic tuning, Safe
/// Mode, imported-settings verification, the Stream Deck apply mode, Tuning only, the window
/// position or anything machine-specific, so restoring one can't apply GPU settings or turn
/// a protection off.
#[derive(Debug, Serialize, Deserialize)]
struct Preferences {
    theme: AppTheme,
    #[serde(default)]
    overlay_theme: Option<AppTheme>,
    hotkeys: HotkeyConfig,
    #[serde(default)]
    overlay_shortcut: OverlayShortcut,
    #[serde(default)]
    ignored_game_exes: Vec<String>,
    /// Saved overlay layouts that differ from the built-in ones.
    // Older readers ignore this key and can still restore the other preferences.
    #[serde(
        default,
        rename = "layouts_v2",
        alias = "layouts",
        deserialize_with = "millivolt_shared::deserialize_layouts"
    )]
    layouts: Vec<OverlayLayout>,
    #[serde(default)]
    profiles_view: CollectionView,
    #[serde(default)]
    results_view: CollectionView,
}

impl Preferences {
    fn from_settings(settings: &AppSettings, layouts: &[OverlayLayout]) -> Self {
        let built_in = built_in_overlay_presets();
        Self {
            theme: settings.theme,
            overlay_theme: settings.overlay_theme,
            hotkeys: settings.hotkeys.clone(),
            overlay_shortcut: settings.overlay_shortcut,
            ignored_game_exes: settings.ignored_game_exes.clone(),
            layouts: layouts
                .iter()
                .filter(|l| !built_in.contains(l))
                .take(MAX_BACKUP_LAYOUTS)
                .cloned()
                .collect(),
            profiles_view: settings.profiles_view,
            results_view: settings.results_view,
        }
    }

    fn valid(&self) -> bool {
        self.layouts.len() <= MAX_BACKUP_LAYOUTS
            && self.layouts.iter().all(|l| l.validate().is_ok())
            && self.ignored_game_exes.len() <= MAX_IGNORED_GAME_EXES
    }
}

/// What restoring preferences changes.
#[derive(Debug, Default, PartialEq)]
struct PreferencesReport {
    shortcuts_skipped: usize,
    layouts: Vec<OverlayLayout>,
    games_added: usize,
}

/// Restore `prefs` into `settings`. A layout is added only where no layout with its ID exists
/// or the local one is the unchanged built-in, so a customized layout is never replaced.
fn restore_preferences(
    settings: &mut AppSettings,
    local_layouts: &[OverlayLayout],
    prefs: &Preferences,
) -> PreferencesReport {
    let mut report = PreferencesReport::default();
    settings.theme = prefs.theme;
    settings.overlay_theme = prefs.overlay_theme;
    settings.overlay_shortcut = prefs.overlay_shortcut;
    settings.profiles_view = prefs.profiles_view;
    settings.results_view = prefs.results_view;
    for action in HotkeyAction::ALL {
        if action == HotkeyAction::ResetToStock {
            continue;
        }
        match super::canonicalize_hotkey(&prefs.hotkeys.binding(action).cloned()) {
            Ok(Some(binding))
                if super::bare_game_key(&binding)
                    || settings.hotkeys.binding(HotkeyAction::ResetToStock) == Some(&binding) =>
            {
                report.shortcuts_skipped += 1
            }
            Ok(binding) => *settings.hotkeys.binding_mut(action) = binding,
            Err(_) => report.shortcuts_skipped += 1,
        }
    }
    for exe in &prefs.ignored_game_exes {
        if settings.ignored_game_exes.len() >= MAX_IGNORED_GAME_EXES {
            break;
        }
        if let Ok(exe) = normalize_game_exe(exe)
            && !settings.ignored_game_exes.contains(&exe)
        {
            settings.ignored_game_exes.push(exe);
            report.games_added += 1;
        }
    }
    let built_in = built_in_overlay_presets();
    for layout in &prefs.layouts {
        let replaceable = match local_layouts
            .iter()
            .find(|l| l.preset_id == layout.preset_id)
        {
            None => true,
            Some(local) => built_in.contains(local) && local != layout,
        };
        if replaceable && layout.validate().is_ok() {
            report.layouts.push(layout.clone());
        }
    }
    report
}

impl PreferencesReport {
    fn summary(&self) -> String {
        let mut text = format!(
            "Restores the app and overlay themes, keyboard shortcuts except Emergency reset to Stock, and view choices, and adds {} and {}.",
            count(self.layouts.len(), "overlay layout", "overlay layouts"),
            count(self.games_added, "ignored game", "ignored games"),
        );
        if self.shortcuts_skipped > 0 {
            text.push_str(&format!(
                " {} can't be used here and stay as they are.",
                count(self.shortcuts_skipped, "shortcut", "shortcuts")
            ));
        }
        text.push_str(
            " Automatic tuning, Safe Mode and profile verification stay as they are, and no GPU settings are applied.",
        );
        text
    }
}

/// What an import changed.
#[derive(Debug, Default, PartialEq, Eq)]
struct ImportReport {
    runs: usize,
    revisions: usize,
    added: usize,
    /// Added with "(imported)" after the name, because a saved profile already uses it.
    renamed: usize,
    already_saved: usize,
    out_of_bounds: usize,
    starred: usize,
    favorites_full: usize,
    /// Profiles whose full stress-test pass on this card came with the file.
    verified: usize,
    /// Added adaptive profiles made from another Stock curve than the saved one.
    rebuild: usize,
    /// Added adaptive profiles while no Stock curve is known.
    adaptive_waiting: usize,
}

impl ImportReport {
    /// What confirming will do, shown before the import (nothing is saved yet).
    fn history_summary(&self) -> String {
        let mut parts = Vec::new();
        if self.runs > 0 {
            parts.push(count(self.runs, "Auto-tune run", "Auto-tune runs"));
        }
        if self.revisions > 0 {
            parts.push(count(
                self.revisions,
                "earlier revision",
                "earlier revisions",
            ));
        }
        parts.join(" and ")
    }

    fn preview(&self, compatibility_pending: bool) -> String {
        let parts: Vec<String> = self
            .sentences(compatibility_pending)
            .into_iter()
            .map(|(_, s)| s)
            .collect();
        parts.join(" ")
    }

    /// The preview's sentences apart from the ones the faded new profiles already show (how
    /// many are added, renamed, and that saved profiles stay).
    fn notes(&self, compatibility_pending: bool) -> String {
        let parts: Vec<String> = self
            .sentences(compatibility_pending)
            .into_iter()
            .filter(|(shown, _)| !shown)
            .map(|(_, s)| s)
            .collect();
        parts.join(" ")
    }

    /// Each preview sentence, `true` when the faded new profiles show the same thing.
    fn sentences(&self, compatibility_pending: bool) -> Vec<(bool, String)> {
        let mut parts = Vec::new();
        // With new profiles the faded cards show what is added; without, this says why not.
        parts.push((
            self.added > 0,
            match (self.added, self.starred) {
                (0, 0) if self.already_saved > 0 => format!(
                    "Nothing new to import: {} in this file {} already saved.",
                    count(self.already_saved, "profile", "profiles"),
                    if self.already_saved == 1 { "is" } else { "are" }
                ),
                (0, 0) => "This file has nothing to import.".to_string(),
                (added, 0) => format!("Adds {}.", count(added, "profile", "profiles")),
                (0, starred) => format!("Adds {}.", count(starred, "favorite", "favorites")),
                (added, starred) => format!(
                    "Adds {} and {}.",
                    count(added, "profile", "profiles"),
                    count(starred, "favorite", "favorites")
                ),
            },
        ));
        if self.runs + self.revisions > 0 {
            if self.added + self.starred == 0 {
                parts.clear();
            }
            parts.push((false, format!("Adds {}.", self.history_summary())));
        }
        if self.already_saved > 0 && (self.added > 0 || self.starred > 0) {
            parts.push((
                false,
                format!(
                    "{} already saved, so {} skipped.",
                    count(self.already_saved, "profile is", "profiles are"),
                    if self.already_saved == 1 {
                        "it is"
                    } else {
                        "they are"
                    }
                ),
            ));
        }
        if self.renamed > 0 {
            parts.push((
                true,
                format!(
                    "{} \"(imported)\" after the name, because you already use that name.",
                    count(self.renamed, "profile gets", "profiles get")
                ),
            ));
        }
        if self.out_of_bounds > 0 {
            parts.push((
                false,
                format!(
                    "{} skipped because {} this card.",
                    count(self.out_of_bounds, "profile is", "profiles are"),
                    if self.out_of_bounds == 1 {
                        "its settings don't fit"
                    } else {
                        "their settings don't fit"
                    }
                ),
            ));
        }
        if self.favorites_full > 0 {
            parts.push((
                false,
                format!(
                    "{} not added because your {MAX_FAVORITE_PROFILES} favorites are taken.",
                    count(self.favorites_full, "favorite is", "favorites are")
                ),
            ));
        }
        if self.verified > 0 {
            parts.push((false, self.verified_sentence()));
        }
        parts.extend(self.adaptive_sentences().into_iter().map(|s| (false, s)));
        if self.added > 0 {
            parts.push((true, "Your saved profiles stay as they are.".to_string()));
        }
        // Only profiles being added are checked against the card.
        if compatibility_pending && self.added > 0 {
            parts.push((
                false,
                "Card checks wait until the service is connected.".to_string(),
            ));
        }
        parts
    }

    fn message(&self, other_gpu: Option<&str>) -> String {
        let mut parts = Vec::new();
        parts.push(match (self.added, self.starred) {
            (0, 0) if self.already_saved > 0 => {
                "Nothing new to import. These profiles are already saved.".to_string()
            }
            (0, 0) => "Nothing was imported.".to_string(),
            (added, 0) => format!("Imported {}.", count(added, "profile", "profiles")),
            (0, starred) => format!("Added {}.", count(starred, "favorite", "favorites")),
            (added, starred) => format!(
                "Imported {} and {}.",
                count(added, "profile", "profiles"),
                count(starred, "favorite", "favorites")
            ),
        });
        if self.runs + self.revisions > 0 {
            if self.added + self.starred == 0 {
                parts.clear();
            }
            parts.push(format!("Added {}.", self.history_summary()));
        }
        if self.out_of_bounds > 0 {
            parts.push(format!(
                "{} skipped because {} outside Millivolt's limits.",
                count(self.out_of_bounds, "profile was", "profiles were"),
                if self.out_of_bounds == 1 {
                    "its settings are"
                } else {
                    "their settings are"
                }
            ));
        }
        if self.favorites_full > 0 {
            parts.push(format!(
                "{} not added because your {MAX_FAVORITE_PROFILES} favorites are taken.",
                count(self.favorites_full, "favorite was", "favorites were")
            ));
        }
        if self.verified > 0 {
            parts.push(self.verified_sentence());
        }
        parts.extend(self.adaptive_sentences());
        if let Some(gpu) = other_gpu.filter(|_| self.added > 0) {
            parts.push(format!(
                "They were made on {gpu}. Run a stress test before you use one every day."
            ));
        }
        parts.join(" ")
    }
}

impl ImportReport {
    /// What added adaptive profiles still need before they can be applied.
    fn adaptive_sentences(&self) -> Vec<String> {
        let mut parts = Vec::new();
        if self.rebuild > 0 {
            parts.push(format!(
                "{} made from another Stock curve. Choose Rebuild on {} after the import, then run a stress test.",
                count(self.rebuild, "adaptive profile was", "adaptive profiles were"),
                if self.rebuild == 1 { "it" } else { "each" }
            ));
        }
        if self.adaptive_waiting > 0 {
            parts.push(format!(
                "{} this card's Stock curve. Choose Capture under Advanced > Stock reference first.",
                count(
                    self.adaptive_waiting,
                    "adaptive profile needs",
                    "adaptive profiles need"
                )
            ));
        }
        parts
    }

    fn verified_sentence(&self) -> String {
        format!(
            "{} passed a full stress test on this card, so {} ready to use every day.",
            count(self.verified, "profile", "profiles"),
            if self.verified == 1 {
                "it is"
            } else {
                "they are"
            }
        )
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The same tuning: same card, curve and memory. Names and IDs don't matter.
pub fn same_settings(a: &TuningProfile, b: &TuningProfile) -> bool {
    a.same_tuning(b)
}

/// The saved custom profile with the same tuning as `profile`, if there is one.
pub fn saved_with_settings<'a>(
    custom: &'a [TuningProfile],
    profile: &TuningProfile,
) -> Option<&'a TuningProfile> {
    custom.iter().find(|p| same_settings(p, profile))
}

/// Every profile ID in use or remembered: custom profiles, vetted presets, Stock, favorites and
/// the service's everyday and applied profiles. A new profile never takes one over its
/// favorites, results or everyday slot.
pub fn taken_profile_ids(
    settings: &AppSettings,
    service: Option<&ServiceState>,
) -> HashSet<String> {
    let mut taken: HashSet<String> = settings
        .custom_profiles
        .iter()
        .map(|p| p.id.as_str().to_string())
        .chain(list_presets().iter().map(|p| p.id.to_string()))
        .chain(
            settings
                .favorite_profiles
                .iter()
                .flatten()
                .map(|id| id.as_str().to_string()),
        )
        .collect();
    taken.extend(
        settings
            .profile_revisions
            .iter()
            .map(|p| p.id.as_str().to_owned()),
    );
    taken.insert("stock".into());
    if let Some(svc) = service {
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

fn taken_ids(g: &MutableState) -> HashSet<String> {
    taken_profile_ids(&g.settings, g.service_state.as_ref())
}

/// `base` (an ASCII ID), or `base-2`, `base-3`, … that `taken` lacks, cut to fit the
/// 48-character ID limit without leaving two hyphens in a row.
pub fn free_profile_id(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let fit = |suffix: &str| {
        let room = ProfileId::MAX_LEN - suffix.len();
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

fn goal_label(result: &AutoTuneRecommendation) -> String {
    if result.goals.is_empty() {
        "More stable".to_string()
    } else {
        result
            .goals
            .iter()
            .map(|g| g.name())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn signed_pct(pct: f64) -> String {
    if pct.abs() < 0.05 {
        "0.0%".into()
    } else if pct < 0.0 {
        format!("\u{2212}{:.1}%", -pct)
    } else {
        format!("+{pct:.1}%")
    }
}

fn auto_tune_description(
    profile: &TuningProfile,
    measured: millivolt_bench_engine::auto_tune::Score,
    stock: millivolt_bench_engine::auto_tune::Score,
) -> String {
    let mut parts = Vec::new();
    if let millivolt_shared::CurveSpec::AdaptiveV1 {
        max_mv, mhz_at_max, ..
    } = profile.curve
    {
        parts.push(format!("Adaptive {max_mv} mV @ {mhz_at_max} MHz"));
    }
    if let millivolt_shared::CurveSpec::Custom { max_mv, mhz_at_max } = profile.curve {
        let mut core = format!("{max_mv} mV cap");
        if let Some(mhz) = mhz_at_max {
            core.push_str(&format!(" @ {mhz} MHz"));
        }
        parts.push(core);
    }
    if let millivolt_shared::MemorySpec::OffsetMhz(mhz) = profile.memory
        && mhz != 0
    {
        parts.push(format!("{mhz:+} MHz VRAM"));
    }
    if stock.fps > 0.0 && stock.watts > 0.0 && measured.fps > 0.0 && measured.watts > 0.0 {
        let dfps = (measured.fps - stock.fps) / stock.fps * 100.0;
        let dw = (measured.watts - stock.watts) / stock.watts * 100.0;
        let power = if millivolt_bench_engine::auto_tune::same_power_as_stock(dw) {
            "same power as Stock".to_string()
        } else {
            format!("{} power", signed_pct(dw))
        };
        parts.push(format!("{} FPS, {power}", signed_pct(dfps)));
    }
    parts.join(" \u{b7} ")
}

/// The custom profile for an Auto-tune result: the saved one with the same tuning, or a new
/// "Auto-tuned N (goals)" profile. `true` when it is new. `also_taken` is an ID the service
/// reported a moment ago that the cached state may not show yet.
pub(super) fn auto_tune_profile(
    g: &MutableState,
    result: &AutoTuneRecommendation,
    stock: millivolt_bench_engine::auto_tune::Score,
    also_taken: Option<&ProfileId>,
) -> Result<(TuningProfile, bool), String> {
    if let Some(saved) = saved_with_settings(&g.settings.custom_profiles, &result.profile) {
        return Ok((saved.clone(), false));
    }
    let mut taken = taken_ids(g);
    if let Some(id) = also_taken {
        taken.insert(id.as_str().to_string());
    }
    let index = (1u32..)
        .find(|n| !taken.contains(&format!("auto-tuned-{n}")))
        .expect("a free Auto-tune ID");
    let mut profile = result.profile.clone();
    profile.id = ProfileId::new(format!("auto-tuned-{index}")).map_err(|e| e.to_string())?;
    profile.name = format!("Auto-tuned {index} ({})", goal_label(result));
    profile.description = auto_tune_description(&profile, result.measured, stock);
    Ok((profile, true))
}

/// Star `id` unless it is starred already. Prefers `slot` when it is free. `false` when every
/// slot is taken.
fn star(settings: &mut AppSettings, id: &ProfileId, slot: Option<usize>) -> bool {
    let slots = &mut settings.favorite_profiles;
    if slots.iter().flatten().any(|f| f == id) {
        return true;
    }
    let free = slot
        .filter(|&i| slots.get(i).is_some_and(Option::is_none))
        .or_else(|| slots.iter().position(Option::is_none));
    match free {
        Some(i) => {
            slots[i] = Some(id.clone());
            true
        }
        None => false,
    }
}

/// Add the profiles and favorites in `file` to `settings`. Nothing saved is replaced: a profile
/// with the same tuning as a saved one is skipped, and one whose ID is taken gets a new ID.
fn merge(
    settings: &mut AppSettings,
    file: ProfileFile,
    mut taken: HashSet<String>,
    verified: &VerifiedPasses,
    reference: Option<&ReferenceCurveDocument>,
) -> ImportReport {
    let mut report = ImportReport::default();
    // Settings that passed on this card count as tested here, also for a saved profile that
    // came from an earlier import.
    let unlocked: Vec<String> = settings
        .imported_settings
        .iter()
        .filter(|key| verified.contains_key(*key))
        .cloned()
        .collect();
    settings
        .imported_settings
        .retain(|key| !verified.contains_key(key));
    report.verified = settings
        .custom_profiles
        .iter()
        .filter(|p| {
            let key = millivolt_shared::tuning_fingerprint(p);
            (unlocked.contains(&key) || matches!(verified.get(&key), Some(Some(_))))
                && (!is_adaptive(p)
                    || reference.is_some_and(|r| millivolt_shared::adaptive::made_from(r, p)))
        })
        .count();
    // File ID -> local ID, for the favorites.
    let mut ids: HashMap<String, ProfileId> = HashMap::new();
    for mut profile in file.profiles {
        if validate_profile(&profile, None).is_err() {
            report.out_of_bounds += 1;
            continue;
        }
        let file_id = profile.id.as_str().to_string();
        if let Some(saved) = saved_with_settings(&settings.custom_profiles, &profile) {
            report.already_saved += 1;
            ids.insert(file_id, saved.id.clone());
            continue;
        }
        if taken.contains(&file_id) {
            let Ok(id) = ProfileId::new(free_profile_id(&file_id, |id| taken.contains(id))) else {
                report.out_of_bounds += 1;
                continue;
            };
            profile.id = id;
        }
        if settings
            .custom_profiles
            .iter()
            .any(|p| p.name == profile.name)
        {
            let name = format!("{} (imported)", profile.name);
            if name.len() <= 128 {
                profile.name = name;
                report.renamed += 1;
            }
        }
        taken.insert(profile.id.as_str().to_string());
        ids.insert(file_id, profile.id.clone());
        let key = millivolt_shared::tuning_fingerprint(&profile);
        // A pass alone doesn't make an adaptive profile ready: it also needs its Stock curve.
        let usable = !is_adaptive(&profile)
            || match reference {
                Some(r) if millivolt_shared::adaptive::made_from(r, &profile) => true,
                Some(_) => {
                    report.rebuild += 1;
                    false
                }
                None => {
                    report.adaptive_waiting += 1;
                    false
                }
            };
        if verified.contains_key(&key) {
            report.verified += usize::from(usable);
        } else if !settings.imported_settings.contains(&key) {
            settings.imported_settings.push(key);
        }
        settings.custom_profiles.push(profile);
        report.added += 1;
    }
    for mut rev in file.revisions {
        if let Some(id) = ids.get(rev.id.as_str()) {
            rev.id = id.clone();
            if !settings.profile_revisions.contains(&rev) {
                let key = millivolt_shared::tuning_fingerprint(&rev);
                if !verified.contains_key(&key)
                    && !settings.imported_settings.contains(&key)
                    && saved_with_settings(&settings.custom_profiles, &rev).is_none()
                {
                    settings.imported_settings.push(key);
                }
                settings.profile_revisions.push(rev);
                report.revisions += 1;
            }
        }
    }
    // Keep the passes, so they still count at the next export.
    let kept: Vec<ImportedPass> = verified
        .values()
        .flatten()
        .filter(|pass| {
            settings
                .custom_profiles
                .iter()
                .chain(&settings.profile_revisions)
                .any(|p| millivolt_shared::tuning_fingerprint(p) == pass.settings)
        })
        .cloned()
        .collect();
    for pass in kept {
        settings
            .imported_passes
            .retain(|p| p.settings != pass.settings || p.gpu_hash != pass.gpu_hash);
        settings.imported_passes.push(pass);
    }
    settings
        .imported_passes
        .sort_by(|a, b| (&a.settings, &a.gpu_hash).cmp(&(&b.settings, &b.gpu_hash)));
    for run in file.runs {
        if let Ok(value) = serde_json::to_value(run)
            && !settings.portable_runs.contains(&value)
        {
            settings.portable_runs.push(value);
            report.runs += 1;
        }
    }
    let presets: HashSet<&str> = list_presets().iter().map(|p| p.id).collect();
    for (slot, id) in file
        .favorites
        .iter()
        .take(MAX_FAVORITE_PROFILES)
        .enumerate()
    {
        let Some(id) = id else { continue };
        let local = match ids.get(id.as_str()) {
            Some(local) => local.clone(),
            // A preset or Stock is the same everywhere. Anything else wasn't in the file.
            None if id.as_str() == "stock" || presets.contains(id.as_str()) => id.clone(),
            None => continue,
        };
        if settings
            .favorite_profiles
            .iter()
            .flatten()
            .any(|f| f == &local)
        {
            continue;
        }
        if star(settings, &local, Some(slot)) {
            report.starred += 1;
        } else {
            report.favorites_full += 1;
        }
    }
    bound_history(settings);
    report
}

/// Earlier versions a profile keeps for **History**.
pub(super) const MAX_REVISIONS_PER_PROFILE: usize = 20;

/// Keeps the newest [`MAX_REVISIONS_PER_PROFILE`] versions of each profile (and at most
/// [`MAX_PROFILES`] in all) and the newest [`MAX_PROFILES`] imported Auto-tune runs, so
/// settings.json stays small however often profiles are edited or imported. Imported-settings
/// fingerprints are kept: they hold back an imported profile until it is tested here, and
/// they only grow by one short hash per imported profile.
pub(super) fn bound_history(settings: &mut AppSettings) {
    let mut per_profile: HashMap<&str, usize> = HashMap::new();
    let mut keep = vec![false; settings.profile_revisions.len()];
    let mut total = 0;
    for (i, rev) in settings.profile_revisions.iter().enumerate().rev() {
        let n = per_profile.entry(rev.id.as_str()).or_default();
        if *n < MAX_REVISIONS_PER_PROFILE && total < MAX_PROFILES {
            *n += 1;
            total += 1;
            keep[i] = true;
        }
    }
    let mut keep = keep.into_iter();
    settings
        .profile_revisions
        .retain(|_| keep.next().unwrap_or(false));
    let excess = settings.portable_runs.len().saturating_sub(MAX_PROFILES);
    if excess > 0 {
        settings.portable_runs.sort_by_key(|run| {
            run.get("created_unix_s")
                .and_then(|t| t.as_u64())
                .unwrap_or_default()
        });
        settings.portable_runs.drain(..excess);
    }
}

fn portable(mut run: AutoTuneRecord) -> AutoTuneRecord {
    if let Some(ctx) = &mut run.context {
        ctx.gpu_hash = None;
        ctx.driver = None;
    }
    run
}

pub struct ImportPreview {
    bytes: Vec<u8>,
    pub summary: String,
    /// Confirming would change something. When it's false the file holds only what is
    /// already saved, so there is nothing to confirm.
    pub changes: bool,
    /// The profiles confirming adds, with the IDs and names they get here, shown faded beside
    /// the saved ones until the user decides.
    pub incoming: Vec<IncomingProfile>,
    /// What the faded profiles don't show: skipped profiles, full favorites, card checks and
    /// restored preferences. Empty when there is nothing more to say.
    pub notes: String,
}

impl Merged {
    /// After confirming, only the message is used.
    fn message(summary: String) -> Self {
        Self {
            summary,
            changes: true,
            incoming: Vec::new(),
            notes: String::new(),
        }
    }
}

/// A profile an import would add.
#[derive(Clone, Debug, PartialEq)]
pub struct IncomingProfile {
    pub profile: TuningProfile,
    /// "(imported)" was added to the name, because a saved profile already uses it.
    pub renamed: bool,
    /// It also takes a free favorite slot.
    pub favorite: bool,
}

/// The result of merging a profile file: the preview, or after confirming, the message.
struct Merged {
    summary: String,
    changes: bool,
    incoming: Vec<IncomingProfile>,
    notes: String,
}

#[derive(Debug, PartialEq)]
pub struct RevisionComparison {
    pub before: TuningProfile,
    pub after: TuningProfile,
    pub core_changed: bool,
    pub memory_changed: bool,
}
impl AppCore {
    pub fn compare_revisions(
        &self,
        id: &ProfileId,
        from: usize,
        to: usize,
    ) -> Option<RevisionComparison> {
        let history = self.profile_history(id);
        let before = history.get(from)?.clone();
        let after = history.get(to)?.clone();
        Some(RevisionComparison {
            core_changed: before.curve != after.curve,
            memory_changed: before.memory != after.memory,
            before,
            after,
        })
    }
    /// Copy only a saved revision, preserving the original and its import restrictions.
    pub fn restore_revision_copy(&self, prior: &TuningProfile) -> Result<(), String> {
        let mut g = self.state.write().map_err(|_| "Settings unavailable")?;
        if !g.settings.profile_revisions.contains(prior) {
            return Err("Review the profile history again.".into());
        }
        if g.settings.custom_profiles.len() >= MAX_PROFILES {
            return Err("Remove a profile before restoring a copy.".into());
        }
        let taken = taken_ids(&g);
        let mut copy = prior.clone();
        let id = free_profile_id("restored", |id| taken.contains(id));
        copy.id = ProfileId::new(id.clone()).map_err(|e| e.to_string())?;
        copy.name = restored_copy_name(&prior.name, &id);
        validate_profile(&copy, None).map_err(|e| e.to_string())?;
        let mut settings = g.settings.clone();
        settings.custom_profiles.push(copy);
        self.persist_settings(&settings)?;
        g.settings = settings;
        drop(g);
        self.emit_state_changed();
        Ok(())
    }

    pub fn profile_history(&self, id: &ProfileId) -> Vec<TuningProfile> {
        let g = self.state.read().unwrap_or_else(|e| e.into_inner());
        g.settings
            .profile_revisions
            .iter()
            .chain(&g.settings.custom_profiles)
            .filter(|p| &p.id == id)
            .cloned()
            .collect()
    }

    pub fn portable_history(&self) -> Vec<AutoTuneRecord> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .settings
            .portable_runs
            .iter()
            .filter_map(|v| serde_json::from_value(v.clone()).ok())
            .collect()
    }

    /// This card's identity hash from NVML, or `None` when NVML can't tell. Mock mode has no
    /// hash and uses an empty one.
    fn card_hash(&self) -> Option<String> {
        super::bench::measurement_context(self.mock_mode)
            .gpu_hash
            .or_else(|| self.mock_mode.then(String::new))
    }

    /// The salt and passes an export carries: each profile whose latest completed stress test
    /// on this card, with any driver, was a full pass.
    fn card_passes<'a>(
        &self,
        profiles: impl Iterator<Item = &'a TuningProfile>,
    ) -> (Option<String>, Vec<CardPass>) {
        let Some(hash) = self.card_hash() else {
            return (None, vec![]);
        };
        let records = self.stress_results();
        let imported = self.imported_passes();
        let mut seen = HashSet::new();
        let passed: Vec<(String, u64)> = profiles
            .filter(|p| !p.is_stock())
            .filter(|p| seen.insert(millivolt_shared::tuning_fingerprint(p)))
            .filter_map(|p| {
                stress_evidence(&records, &imported, p, &hash)
                    .filter(|e| e.passed)
                    .map(|e| (millivolt_shared::tuning_fingerprint(p), e.at_unix_s))
            })
            .collect();
        let Some(salt) = (!passed.is_empty()).then(new_card_salt).flatten() else {
            return (None, vec![]);
        };
        let card = card_key(&salt, &hash);
        let passes = passed
            .into_iter()
            .map(|(settings, passed_unix_s)| CardPass {
                settings,
                card: card.clone(),
                passed_unix_s,
            })
            .collect();
        (Some(salt), passes)
    }

    fn imported_passes(&self) -> Vec<ImportedPass> {
        self.state
            .read()
            .map(|g| g.settings.imported_passes.clone())
            .unwrap_or_default()
    }

    /// Settings in `file` that passed a full stress test on this card, unless a newer test here
    /// failed.
    fn passed_on_this_card(&self, file: &ProfileFile) -> VerifiedPasses {
        let (Some(salt), false) = (&file.card_salt, file.passes.is_empty()) else {
            return VerifiedPasses::new();
        };
        let Some(hash) = self.card_hash() else {
            return VerifiedPasses::new();
        };
        let card = card_key(salt, &hash);
        let records = self.stress_results();
        let imported = self.imported_passes();
        // A date in the future would outrank every later failure.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut verified = VerifiedPasses::new();
        for p in file.profiles.iter().chain(&file.revisions) {
            let settings = millivolt_shared::tuning_fingerprint(p);
            let Some(at) = file
                .passes
                .iter()
                .filter(|pass| pass.card == card && pass.settings == settings)
                .map(|pass| pass.passed_unix_s.min(now))
                .max()
            else {
                continue;
            };
            let known = stress_evidence(&records, &imported, p, &hash);
            let keep = match known {
                Some(e) if e.at_unix_s >= at && !e.passed => continue,
                Some(e) if e.at_unix_s >= at => None,
                _ => Some(ImportedPass {
                    settings: settings.clone(),
                    gpu_hash: hash.clone(),
                    passed_unix_s: at,
                }),
            };
            verified.insert(settings, keep);
        }
        verified
    }

    /// Whether an adaptive profile fits the saved Stock curve. Other profiles always do.
    fn check_adaptive(&self, p: &TuningProfile) -> Result<(), String> {
        if !is_adaptive(p) {
            return Ok(());
        }
        let g = self.state.read().map_err(|_| "Settings unavailable")?;
        match &g.reference_curve {
            Some(r) if !millivolt_shared::adaptive::made_from(r, p) => Err(NEEDS_REBUILD.into()),
            Some(_) => Ok(()),
            None if g
                .service_state
                .as_ref()
                .is_some_and(|s| !s.reference_curve_stored) =>
            {
                Err(ADAPTIVE_NEEDS_REFERENCE.into())
            }
            // Stored but not read yet: the service checks it.
            None => Ok(()),
        }
    }

    /// Make a saved adaptive profile again from the Stock curve saved now, keeping its voltage,
    /// memory and (nearest) clock. The earlier version stays in **History**. Nothing is applied.
    pub fn rebuild_profile(&self, id: &ProfileId) -> Result<(), String> {
        let reference = self.tune_device()?.reference;
        let mut g = self.state.write().map_err(|_| "Settings unavailable")?;
        let mut settings = g.settings.clone();
        let saved = settings
            .custom_profiles
            .iter_mut()
            .find(|p| &p.id == id)
            .ok_or("That profile is no longer saved.")?;
        if millivolt_shared::adaptive::made_from(&reference, saved) {
            return Ok(());
        }
        let rebuilt = millivolt_shared::adaptive::rebuild(&reference, saved).map_err(|_| {
            "This profile can't be rebuilt from the saved Stock curve. Make a new one with the Focus curve editor."
        })?;
        let before = std::mem::replace(saved, rebuilt.clone());
        // Imported settings that weren't tested on this card stay held back.
        let key = millivolt_shared::tuning_fingerprint(&rebuilt);
        if settings
            .imported_settings
            .contains(&millivolt_shared::tuning_fingerprint(&before))
            && !settings.imported_settings.contains(&key)
        {
            settings.imported_settings.push(key);
        }
        settings.profile_revisions.push(before);
        bound_history(&mut settings);
        self.persist_settings(&settings)?;
        g.settings = settings;
        drop(g);
        self.emit_state_changed();
        Ok(())
    }

    pub(super) fn check_imported(&self, p: &TuningProfile, daily: bool) -> Result<(), String> {
        if p.is_stock() {
            return Ok(());
        }
        self.check_adaptive(p)?;
        let key = millivolt_shared::tuning_fingerprint(p);
        let (untested, imported_pass) = {
            let g = self.state.read().map_err(|_| "Settings unavailable")?;
            (
                g.settings.imported_settings.contains(&key),
                g.settings
                    .imported_passes
                    .iter()
                    .any(|pass| pass.settings == key),
            )
        };
        if !untested {
            if daily && imported_pass {
                let hash = self.card_hash().ok_or("Check the GPU first.")?;
                if !stress_evidence(&self.stress_results(), &self.imported_passes(), p, &hash)
                    .is_some_and(|e| e.passed)
                {
                    return Err(NEEDS_STRESS_PASS.into());
                }
            }
            return Ok(());
        }
        // A fresh install has no Stock curve to check imported settings against yet.
        // A capture fills the cached curve before the next state refresh reports it stored.
        let reference_stored = self.state.read().map_or(true, |g| {
            g.reference_curve.is_some()
                || g.service_state
                    .as_ref()
                    .is_none_or(|s| s.reference_curve_stored)
        });
        if !reference_stored {
            return Err(NEEDS_REFERENCE.into());
        }
        let device = self.tune_device()?;
        validate_profile(p, Some(&device.reference)).map_err(|e| e.to_string())?;
        if matches!(p.memory,millivolt_shared::MemorySpec::OffsetMhz(n) if n>device.memory_limit.unwrap_or(0))
            || matches!(p.memory, millivolt_shared::MemorySpec::OffsetPct(_))
        {
            return Err("Check the memory offset on this card first.".into());
        }
        if !daily {
            return Ok(());
        }
        // Any driver: Millivolt keeps using its own profiles after a driver update too.
        let ctx = device.context.ok_or("Check the GPU first.")?;
        if !self.mock_mode && ctx.gpu_hash.is_none() {
            return Err("Check the GPU first.".into());
        }
        let passed = stress_evidence(
            &self.stress_results(),
            &self.imported_passes(),
            p,
            ctx.gpu_hash.as_deref().unwrap_or_default(),
        )
        .is_some_and(|e| e.passed);
        if !passed {
            return Err(NEEDS_STRESS_PASS.into());
        }
        Ok(())
    }

    /// Save a verified Auto-tune result to Custom profiles without starring or applying it.
    pub fn save_auto_tune_profile(&self, shown: &TuningProfile) -> Result<String, String> {
        self.save_auto_tune_result(shown, false)
    }

    /// Save a verified Auto-tune result to the custom profiles and star it, without applying
    /// it. The search stays open, so the other results can be saved too.
    pub fn save_auto_tune_favorite(&self, shown: &TuningProfile) -> Result<String, String> {
        self.save_auto_tune_result(shown, true)
    }

    /// Save a verified result from an archived Auto-tune run to Custom profiles.
    pub fn save_archived_auto_tune_profile(
        &self,
        record_id: &str,
        result_index: usize,
    ) -> Result<String, String> {
        self.save_archived_auto_tune_result(record_id, result_index, false)
    }

    /// Save and star a verified result from an archived Auto-tune run.
    pub fn save_archived_auto_tune_favorite(
        &self,
        record_id: &str,
        result_index: usize,
    ) -> Result<String, String> {
        self.save_archived_auto_tune_result(record_id, result_index, true)
    }

    fn save_archived_auto_tune_result(
        &self,
        record_id: &str,
        result_index: usize,
        star_it: bool,
    ) -> Result<String, String> {
        let record = self
            .bench
            .store
            .load_auto_tune_record(record_id)
            .map_err(|_| "That past Auto-tune run is no longer available.".to_string())?;
        let result = record
            .results
            .get(result_index)
            .ok_or_else(|| "That Auto-tune result is no longer available.".to_string())?;
        self.save_recommendation(result, record.stock, star_it)
    }

    fn save_auto_tune_result(
        &self,
        shown: &TuningProfile,
        star_it: bool,
    ) -> Result<String, String> {
        let (AutoTuneState::Finished {
            result: AutoTuneDecision::Recommend { stock, results },
        }
        | AutoTuneState::Paused {
            stock,
            verified: results,
            ..
        }) = self.auto_tune_state()
        else {
            return Err("There is no verified result to save.".into());
        };
        let Some(result) = results.iter().find(|r| &r.profile == shown) else {
            return Err("The recommendation changed. Review it again.".into());
        };
        self.save_recommendation(result, stock, star_it)
    }

    fn save_recommendation(
        &self,
        result: &AutoTuneRecommendation,
        stock: millivolt_bench_engine::auto_tune::Score,
        star_it: bool,
    ) -> Result<String, String> {
        let mut g = self
            .state
            .write()
            .map_err(|_| "state lock poisoned".to_string())?;
        let (profile, new) = auto_tune_profile(&g, result, stock, None)?;
        if new {
            validate_profile(&profile, None).map_err(|e| e.to_string())?;
            g.settings.custom_profiles.push(profile.clone());
        }
        let starred = star_it && star(&mut g.settings, &profile.id, None);
        let saved = self.persist_live_settings(&g.settings);
        drop(g);
        self.emit_state_changed();
        saved?;
        Ok(if !star_it {
            if new {
                format!("Saved {} to Custom profiles", profile.name)
            } else {
                format!("Already saved as {}", profile.name)
            }
        } else if starred {
            format!("Saved {} as a favorite", profile.name)
        } else {
            format!(
                "Saved {} to Custom profiles. Your {MAX_FAVORITE_PROFILES} favorites are taken.",
                profile.name
            )
        })
    }

    fn default_export_dir(&self) -> PathBuf {
        std::env::var_os("USERPROFILE")
            .map(|p| PathBuf::from(p).join("Documents"))
            .unwrap_or_else(|| self.paths.root.clone())
    }

    /// `Documents\millivolt-profiles.json` (the export dialog's default).
    pub fn default_profiles_export_path(&self) -> PathBuf {
        self.default_export_dir().join("millivolt-profiles.json")
    }

    /// `Documents\millivolt-profile-<name>.json` (the export dialog's default for one profile).
    /// Characters Windows doesn't allow in file names become `-`.
    pub fn default_profile_export_path(&self, profile: &TuningProfile) -> PathBuf {
        let name: String = profile
            .name
            .trim()
            .chars()
            .map(|c| {
                if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                    '-'
                } else {
                    c
                }
            })
            .collect();
        let name = name.trim_end_matches(['.', ' ']);
        let name = if name.is_empty() { "profile" } else { name };
        self.default_export_dir()
            .join(format!("millivolt-profile-{name}.json"))
    }

    /// Write one saved profile, with its earlier revisions and its stress-test pass on this
    /// card, in `millivolt-profiles.json` format. Favorites and Auto-tune runs stay out.
    pub fn export_profile(&self, id: &ProfileId, path: &Path) -> Result<String, String> {
        let (profile, revisions, gpu) = {
            let g = self.state.read().unwrap_or_else(|e| e.into_inner());
            let profile = g
                .settings
                .custom_profiles
                .iter()
                .find(|p| &p.id == id)
                .cloned()
                .ok_or("That profile is no longer saved.")?;
            let revisions: Vec<TuningProfile> = g
                .settings
                .profile_revisions
                .iter()
                .filter(|p| &p.id == id)
                .cloned()
                .collect();
            (profile, revisions, gpu_name(&g))
        };
        let (card_salt, passes) = self.card_passes(std::iter::once(&profile).chain(&revisions));
        let name = profile.name.clone();
        write_profile_file(
            ProfileFile {
                card_salt,
                passes,
                format: FORMAT.into(),
                version: VERSION,
                gpu,
                revisions,
                runs: vec![],
                profiles: vec![profile],
                favorites: vec![],
                preferences: None,
            },
            path,
        )?;
        Ok(format!("Exported {name}"))
    }

    /// `Documents\millivolt-auto-tune-<id>.json` (export dialog default for a past run).
    pub fn default_auto_tune_record_export_path(&self, record: &AutoTuneRecord) -> PathBuf {
        self.default_export_dir()
            .join(format!("millivolt-auto-tune-{}.json", record.id))
    }

    /// Write one archived Auto-tune run's verified results in `millivolt-profiles.json` format.
    pub fn export_auto_tune_record(&self, record_id: &str, path: &Path) -> Result<String, String> {
        let record = self
            .bench
            .store
            .load_auto_tune_record(record_id)
            .map_err(|_| "That past Auto-tune run is no longer available.".to_string())?;
        let mut profiles = Vec::with_capacity(record.results.len());
        for (i, result) in record.results.iter().enumerate() {
            let index = i + 1;
            let mut profile = result.profile.clone();
            profile.id =
                ProfileId::new(format!("auto-tuned-{index}")).map_err(|e| e.to_string())?;
            profile.name = format!("Auto-tuned {index} ({})", goal_label(result));
            profile.description = auto_tune_description(&profile, result.measured, record.stock);
            validate_profile(&profile, None).map_err(|e| e.to_string())?;
            profiles.push(profile);
        }
        let (card_salt, passes) = self.card_passes(profiles.iter());
        let file = ProfileFile {
            card_salt,
            passes,
            format: FORMAT.into(),
            version: VERSION,
            runs: vec![portable(record.clone())],
            revisions: vec![],
            gpu: (!record.gpu_name.trim().is_empty()).then_some(record.gpu_name),
            profiles,
            favorites: Vec::new(),
            preferences: None,
        };
        write_profile_file(file, path)
    }

    /// Write every custom profile and the favorite slots to `path`.
    pub fn export_profiles(&self, path: &Path) -> Result<String, String> {
        self.write_backup(path, false)
    }

    /// Cards or List for **Custom profiles** (remembered).
    pub fn set_profiles_view(&self, view: CollectionView) -> Result<(), String> {
        self.update_view(|s| s.profiles_view = view)
    }

    /// Cards or Table for Auto-tune results (remembered).
    pub fn set_results_view(&self, view: CollectionView) -> Result<(), String> {
        self.update_view(|s| s.results_view = view)
    }

    fn update_view(&self, change: impl FnOnce(&mut AppSettings)) -> Result<(), String> {
        let mut g = self
            .state
            .write()
            .map_err(|_| "state lock poisoned".to_string())?;
        let mut settings = g.settings.clone();
        change(&mut settings);
        if settings == g.settings {
            return Ok(());
        }
        self.persist_settings(&settings)?;
        g.settings = settings;
        drop(g);
        self.emit_state_changed();
        Ok(())
    }

    /// Folders to look in when something went wrong.
    pub fn log_folders(&self) -> Vec<PathBuf> {
        self.paths.log_folders()
    }

    /// `Documents\millivolt-backup.json` (the settings backup dialog's default).
    pub fn default_backup_path(&self) -> PathBuf {
        self.default_export_dir().join("millivolt-backup.json")
    }

    /// A settings backup: everything [`Self::export_profiles`] writes plus the app
    /// preferences. Restore it with [`Self::preview_import`].
    pub fn export_settings_backup(&self, path: &Path) -> Result<String, String> {
        self.write_backup(path, true)
    }

    fn write_backup(&self, path: &Path, with_preferences: bool) -> Result<String, String> {
        let (profiles, revisions) = {
            let g = self.state.read().unwrap_or_else(|e| e.into_inner());
            (
                g.settings.custom_profiles.clone(),
                g.settings.profile_revisions.clone(),
            )
        };
        let (card_salt, passes) = self.card_passes(profiles.iter().chain(&revisions));
        let file = {
            let g = self.state.read().unwrap_or_else(|e| e.into_inner());
            ProfileFile {
                card_salt,
                passes,
                format: FORMAT.into(),
                version: VERSION,
                gpu: gpu_name(&g),
                revisions,
                runs: export_runs(
                    self.auto_tune_history(),
                    g.settings
                        .portable_runs
                        .iter()
                        .filter_map(|v| serde_json::from_value(v.clone()).ok()),
                ),
                profiles,
                favorites: g.settings.favorite_profiles.to_vec(),
                preferences: with_preferences
                    .then(|| Preferences::from_settings(&g.settings, &g.layouts)),
            }
        };
        let message = write_profile_file(file, path)?;
        Ok(if with_preferences {
            format!("{message} and your preferences")
        } else {
            message
        })
    }

    /// Add the profiles and favorites from a file made by [`Self::export_profiles`].
    pub fn import_profiles(&self, path: &Path) -> Result<String, String> {
        self.confirm_import(self.preview_import(path)?)
    }
    pub fn preview_import(&self, path: &Path) -> Result<ImportPreview, String> {
        use std::io::Read;
        let size = fs::metadata(path)
            .map_err(|e| format!("Couldn't read the file. {e}"))?
            .len();
        if size > MAX_FILE_BYTES {
            return Err(NOT_A_PROFILE_FILE.into());
        }
        let mut bytes = vec![];
        fs::File::open(path)
            .and_then(|f| f.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        let merged = self.merge_file(&bytes, None)?;
        Ok(ImportPreview {
            bytes,
            summary: merged.summary,
            changes: merged.changes,
            incoming: merged.incoming,
            notes: merged.notes,
        })
    }
    pub fn confirm_import(&self, preview: ImportPreview) -> Result<String, String> {
        self.merge_file(&preview.bytes, Some(&preview.summary))
            .map(|merged| merged.summary)
    }
    /// Merges the file into a copy of the settings. Without `reviewed` it returns the preview
    /// and whether confirming would change anything; with it, it saves and returns the result.
    fn merge_file(&self, bytes: &[u8], reviewed: Option<&str>) -> Result<Merged, String> {
        let mut file = parse(bytes)?;
        // Runs archived on this PC are already in Past runs.
        let local: HashSet<String> = self.auto_tune_history().into_iter().map(|r| r.id).collect();
        file.runs.retain(|r| !local.contains(&r.id));
        let device = self.tune_device().ok();
        let verified = self.passed_on_this_card(&file);
        let compatible = |p: &TuningProfile| {
            device.as_ref().is_none_or(|d| {
                let limit = d.memory_limit.unwrap_or(0);
                // An adaptive profile from another capture is kept when it can be rebuilt.
                let fits = if millivolt_shared::adaptive::made_from(&d.reference, p) {
                    validate_profile(p, Some(&d.reference)).is_ok()
                } else {
                    validate_profile(p, None).is_ok()
                        && millivolt_shared::adaptive::rebuild(&d.reference, p).is_ok()
                };
                fits && !matches!(p.memory,millivolt_shared::MemorySpec::OffsetMhz(n) if n>limit)
            })
        };
        let before = file.profiles.len();
        file.profiles.retain(&compatible);
        file.revisions.retain(compatible);
        let skipped = before - file.profiles.len();
        let mut g = self
            .state
            .write()
            .map_err(|_| "state lock poisoned".to_string())?;
        let here = gpu_name(&g);
        let other_gpu = file
            .gpu
            .clone()
            .filter(|made_on| here.as_ref().is_some_and(|here| here != made_on));
        let taken = taken_ids(&g);
        let mut settings = g.settings.clone();
        let restored = file
            .preferences
            .take()
            .map(|prefs| restore_preferences(&mut settings, &g.layouts, &prefs));
        let mut report = merge(
            &mut settings,
            file,
            taken,
            &verified,
            device.as_ref().map(|d| &d.reference),
        );
        // An imported copy must not turn existing local tuning into untested settings.
        let local: HashSet<_> = g
            .settings
            .custom_profiles
            .iter()
            .chain(&g.settings.profile_revisions)
            .chain(
                g.service_state
                    .iter()
                    .flat_map(|state| state.daily_profile.iter().chain(&state.session_profile)),
            )
            .map(millivolt_shared::tuning_fingerprint)
            .collect();
        settings
            .imported_settings
            .retain(|key| !local.contains(key) || g.settings.imported_settings.contains(key));
        report.out_of_bounds += skipped;
        let mut summary = report.preview(device.is_none());
        let mut notes = report.notes(device.is_none());
        if let Some(restored) = &restored {
            summary = format!("{} {}", summary.trim_end(), restored.summary());
            notes = format!("{notes} {}", restored.summary()).trim().to_string();
        }
        let Some(reviewed) = reviewed else {
            let saved = &g.settings.custom_profiles;
            let incoming = settings
                .custom_profiles
                .iter()
                .filter(|p| !saved.iter().any(|s| s.id == p.id))
                .map(|p| IncomingProfile {
                    renamed: p
                        .name
                        .strip_suffix(" (imported)")
                        .is_some_and(|name| saved.iter().any(|s| s.name == name)),
                    favorite: settings
                        .favorite_profiles
                        .iter()
                        .flatten()
                        .any(|f| f == &p.id),
                    profile: p.clone(),
                })
                .collect();
            return Ok(Merged {
                changes: restored.is_some() || settings != g.settings,
                summary,
                incoming,
                notes,
            });
        };
        if summary != reviewed {
            return Err("Profiles changed. Review the import again.".into());
        }
        self.persist_settings(&settings)?;
        g.settings = settings;
        let Some(restored) = restored else {
            drop(g);
            self.emit_state_changed();
            return Ok(Merged::message(report.message(other_gpu.as_deref())));
        };
        let mut failed_layouts = 0;
        for layout in &restored.layouts {
            if let Err(e) = self.paths.save_layout(layout) {
                failed_layouts += 1;
                tracing::warn!(error = %e, "couldn't save a restored overlay layout");
                continue;
            }
            match g
                .layouts
                .iter_mut()
                .find(|l| l.preset_id == layout.preset_id)
            {
                Some(local) => *local = layout.clone(),
                None => g.layouts.push(layout.clone()),
            }
        }
        let mut live = g
            .layouts
            .iter()
            .find(|l| l.preset_id == g.active_layout.preset_id)
            .cloned()
            .unwrap_or_else(|| g.active_layout.clone());
        g.active_layout = live.clone();
        live.theme = g.settings.effective_overlay_theme();
        let ignored = g.settings.ignored_game_exes.clone();
        drop(g);
        if restored.games_added > 0 {
            self.send_hub_control(super::HubControl::SetIgnoredGames(ignored));
        }
        self.reapply_hotkeys();
        self.send_hub_control(super::HubControl::UpdateLayout(Box::new(live)));
        self.emit_state_changed();
        if failed_layouts > 0 {
            return Err(format!(
                "Preferences restored, but {failed_layouts} overlay layouts could not be saved."
            ));
        }
        Ok(Merged::message(format!(
            "{} Your preferences are restored.",
            report.message(other_gpu.as_deref())
        )))
    }
}

/// Local runs and imported copies, once each by ID, newest first and at most
/// [`MAX_PROFILES`]. Restoring a backup on the same PC imports copies of local runs.
fn export_runs(
    local: Vec<AutoTuneRecord>,
    imported: impl Iterator<Item = AutoTuneRecord>,
) -> Vec<AutoTuneRecord> {
    let mut runs: Vec<_> = local.into_iter().chain(imported).map(portable).collect();
    runs.sort_by_key(|r| std::cmp::Reverse(r.created_unix_s));
    let mut seen = HashSet::new();
    runs.retain(|r| seen.insert(r.id.clone()));
    runs.truncate(MAX_PROFILES);
    runs
}

fn restored_copy_name(prior_name: &str, id: &str) -> String {
    let suffix = format!(" ({id})");
    let max_base = 128usize.saturating_sub(suffix.len());
    let trimmed = prior_name.trim();
    let base = if trimmed.len() <= max_base {
        trimmed
    } else {
        let end = trimmed
            .char_indices()
            .take_while(|&(i, ch)| i + ch.len_utf8() <= max_base)
            .last()
            .map_or(0, |(i, ch)| i + ch.len_utf8());
        trimmed[..end].trim_end()
    };
    if base.is_empty() {
        format!("Restored ({id})")
    } else {
        format!("{base}{suffix}")
    }
}

fn write_profile_file(mut file: ProfileFile, path: &Path) -> Result<String, String> {
    let mut json = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    // Leave out the oldest Auto-tune runs rather than refuse the backup.
    while json.len() as u64 > MAX_FILE_BYTES && !file.runs.is_empty() {
        let excess = json.len() - MAX_FILE_BYTES as usize;
        let per_run = json.len() / (file.runs.len() + 1);
        let keep = file
            .runs
            .len()
            .saturating_sub(excess.div_ceil(per_run.max(1)).max(1));
        file.runs.truncate(keep);
        json = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    }
    parse(json.as_bytes())?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|e| format!("Couldn't create the folder. {e}"))?;
    }
    crate::storage::atomic_write(path, json.as_bytes())
        .map_err(|e| format!("Couldn't save the file. {e:#}"))?;
    Ok(format!(
        "Exported {}",
        count(file.profiles.len(), "profile", "profiles")
    ))
}

fn parse(bytes: &[u8]) -> Result<ProfileFile, String> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(NOT_A_PROFILE_FILE.into());
    }
    // A future payload may no longer fit the current types.
    #[derive(Deserialize)]
    struct Header {
        format: String,
        version: u32,
    }
    let header: Header =
        serde_json::from_slice(bytes).map_err(|_| NOT_A_PROFILE_FILE.to_string())?;
    if header.format != FORMAT {
        return Err(NOT_A_PROFILE_FILE.into());
    }
    if header.version > VERSION {
        return Err(
            "This file comes from a newer Millivolt. Update Millivolt, then import it again."
                .into(),
        );
    }
    let mut file: ProfileFile =
        serde_json::from_slice(bytes).map_err(|_| NOT_A_PROFILE_FILE.to_string())?;
    let mut ids = HashSet::new();
    if file.version == 0
        || file.profiles.iter().any(|p| {
            !ids.insert(p.id.clone())
                || p.name.chars().any(char::is_control)
                || p.description.len() > 4096
        })
        || file.revisions.len() > MAX_PROFILES
        || file
            .revisions
            .iter()
            .any(|p| !ids.contains(&p.id) || validate_profile(p, None).is_err())
        || file.runs.len() > MAX_PROFILES
        || file.runs.iter().any(|r| {
            !r.stock.valid()
                || r.results.len() > 3
                || r.results
                    .iter()
                    .any(|v| !v.measured.valid() || validate_profile(&v.profile, None).is_err())
        })
        || file.profiles.len() > MAX_PROFILES
        || file.favorites.len() > MAX_FAVORITE_PROFILES
        || file.preferences.as_ref().is_some_and(|p| !p.valid())
        || file
            .card_salt
            .as_deref()
            .is_some_and(|s| !is_hex(s, SALT_HEX_LEN))
        || file.passes.len() > 2 * MAX_PROFILES
        || file
            .passes
            .iter()
            .any(|p| !is_hex(&p.card, 64) || p.settings.len() > 4096)
    {
        return Err(NOT_A_PROFILE_FILE.into());
    }
    file.runs = file.runs.into_iter().map(portable).collect();
    Ok(file)
}

fn gpu_name(g: &MutableState) -> Option<String> {
    g.telemetry
        .as_ref()
        .map(|t| t.gpu.name.clone())
        .or_else(|| g.tuner_status.as_ref().and_then(|t| t.gpu_name.clone()))
        .filter(|n| !n.trim().is_empty())
}

#[cfg(test)]
mod tests;
