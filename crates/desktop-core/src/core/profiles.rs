//! Saving Auto-tune results as favorites, and exporting and importing saved profiles, so a
//! user can keep a copy anywhere they like (a cloud folder, a USB stick).
//!
//! An imported file is untrusted input: its size and shape are checked, every profile goes
//! through the shared bounds check, and nothing already saved is replaced.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use millivolt_shared::{
    ActiveTuningState, AppSettings, MAX_FAVORITE_PROFILES, ProfileId, ServiceState, TuningProfile,
    list_presets, validate_profile,
};
use serde::{Deserialize, Serialize};

use super::bench::{AutoTuneDecision, AutoTuneRecommendation, AutoTuneRecord, AutoTuneState};
use super::{AppCore, MutableState};

const FORMAT: &str = "millivolt-profiles";
const VERSION: u32 = 1;
/// Far above any real file (a profile is a few hundred bytes).
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_PROFILES: usize = 500;
const NOT_A_PROFILE_FILE: &str = "This isn't a Millivolt profile file, or it is damaged.";

/// `millivolt-profiles.json`: the saved custom profiles and the favorite slots.
#[derive(Debug, Serialize, Deserialize)]
struct ProfileFile {
    format: String,
    version: u32,
    /// The card the profiles were made on, so an import on another card can say so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gpu: Option<String>,
    profiles: Vec<TuningProfile>,
    /// Favorite slots in order (Favorite 1, 2, 3). They may name a vetted preset or Stock.
    #[serde(default)]
    favorites: Vec<Option<ProfileId>>,
}

/// What an import changed.
#[derive(Debug, Default, PartialEq, Eq)]
struct ImportReport {
    added: usize,
    already_saved: usize,
    out_of_bounds: usize,
    starred: usize,
    favorites_full: usize,
}

impl ImportReport {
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
        if let Some(gpu) = other_gpu.filter(|_| self.added > 0) {
            parts.push(format!(
                "They were made on {gpu}. Run a stress test before you use one every day."
            ));
        }
        parts.join(" ")
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The same tuning: same card, curve and memory. Names and IDs don't matter.
pub fn same_settings(a: &TuningProfile, b: &TuningProfile) -> bool {
    a.gpu == b.gpu && a.curve == b.curve && a.memory == b.memory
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

/// The custom profile for an Auto-tune result: the saved one with the same tuning, or a new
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
        parts.push(format!(
            "{} FPS, {} power",
            signed_pct(dfps),
            signed_pct(dw)
        ));
    }
    parts.join(" \u{b7} ")
}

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
) -> ImportReport {
    let mut report = ImportReport::default();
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
            }
        }
        taken.insert(profile.id.as_str().to_string());
        ids.insert(file_id, profile.id.clone());
        settings.custom_profiles.push(profile);
        report.added += 1;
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
    report
}

impl AppCore {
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
        let AutoTuneState::Finished {
            result: AutoTuneDecision::Recommend { stock, results },
        } = self.auto_tune_state()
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
        let settings = g.settings.clone();
        drop(g);
        self.emit_state_changed();
        self.persist_settings(&settings)?;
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
        let file = ProfileFile {
            format: FORMAT.into(),
            version: VERSION,
            gpu: (!record.gpu_name.trim().is_empty()).then_some(record.gpu_name),
            profiles,
            favorites: Vec::new(),
        };
        write_profile_file(&file, path)
    }

    /// Write every custom profile and the favorite slots to `path`.
    pub fn export_profiles(&self, path: &Path) -> Result<String, String> {
        let file = {
            let g = self.state.read().unwrap_or_else(|e| e.into_inner());
            ProfileFile {
                format: FORMAT.into(),
                version: VERSION,
                gpu: gpu_name(&g),
                profiles: g.settings.custom_profiles.clone(),
                favorites: g.settings.favorite_profiles.to_vec(),
            }
        };
        write_profile_file(&file, path)
    }

    /// Add the profiles and favorites from a file made by [`Self::export_profiles`].
    pub fn import_profiles(&self, path: &Path) -> Result<String, String> {
        let size = fs::metadata(path)
            .map_err(|e| format!("Couldn't read the file. {e}"))?
            .len();
        if size > MAX_FILE_BYTES {
            return Err(NOT_A_PROFILE_FILE.into());
        }
        let bytes = fs::read(path).map_err(|e| format!("Couldn't read the file. {e}"))?;
        let file = parse(&bytes)?;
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
        let report = merge(&mut g.settings, file, taken);
        let settings = g.settings.clone();
        drop(g);
        if report.added + report.starred > 0 {
            self.emit_state_changed();
            self.persist_settings(&settings)?;
        }
        Ok(report.message(other_gpu.as_deref()))
    }
}

fn write_profile_file(file: &ProfileFile, path: &Path) -> Result<String, String> {
    let json = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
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
    let file: ProfileFile =
        serde_json::from_slice(bytes).map_err(|_| NOT_A_PROFILE_FILE.to_string())?;
    if file.format != FORMAT {
        return Err(NOT_A_PROFILE_FILE.into());
    }
    if file.version > VERSION {
        return Err(
            "This file comes from a newer Millivolt. Update Millivolt, then import it again."
                .into(),
        );
    }
    if file.profiles.len() > MAX_PROFILES || file.favorites.len() > MAX_FAVORITE_PROFILES {
        return Err(NOT_A_PROFILE_FILE.into());
    }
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
