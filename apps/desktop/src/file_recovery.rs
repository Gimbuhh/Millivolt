//! The message about files that were damaged, above every page until the user dismisses it.

use std::path::PathBuf;

use gpui::{Context, Div, prelude::*};
use millivolt_desktop_core::core::DesktopStateSnapshot;
use millivolt_shared::{FileProblem, FileRecovery, StateFileKind};

use crate::theme::{AMBER, AMBER_TEXT, CORAL, CORAL_SOFT};
use crate::view::MainView;
use crate::widgets::{Btn, banner, banner_text, button_sm};

/// What the file held, inside a sentence.
fn content(file: StateFileKind) -> &'static str {
    match file {
        StateFileKind::AppSettings => "your settings and custom profiles",
        StateFileKind::OverlayLayout => "an overlay layout",
        StateFileKind::GamingHours => "your gaming hours",
        StateFileKind::EverydayProfile => "your everyday profile",
        StateFileKind::CrashHistory => "the crash history",
        StateFileKind::StockCurve => "the saved Stock curve",
        StateFileKind::UpdateSettings => "your update settings",
    }
}

/// "a", "a and b" or "a, b and c", without repeats.
fn listed(files: &[&FileRecovery]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for name in files.iter().map(|r| content(r.file)) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    joined(&names)
}

fn joined(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Title and body. `undervolt_waits`: an everyday profile is saved but turned off.
fn message(files: &[FileRecovery], undervolt_waits: bool) -> (String, String) {
    let (restored, lost): (Vec<_>, Vec<_>) = files.iter().partition(|r| r.restored);
    let newer = files.iter().all(|r| r.problem == FileProblem::Newer);
    let title = if !lost.is_empty() {
        format!("Millivolt couldn’t read {}", listed(&lost))
    } else if newer {
        "Millivolt found files from a newer version".into()
    } else if restored.len() == 1 {
        "Millivolt repaired a damaged file".into()
    } else {
        "Millivolt repaired damaged files".into()
    };

    let mut body = Vec::new();
    if !lost.is_empty() {
        body.push(
            match (newer, lost.len()) {
                (true, 1) => "A newer Millivolt version saved this. This version starts over.",
                (true, _) => "A newer Millivolt version saved these. This version starts over.",
                (false, 1) => "This starts over.",
                (false, _) => "These start over.",
            }
            .to_string(),
        );
    }
    if !restored.is_empty() {
        body.push(format!("Restored from a copy: {}.", listed(&restored)));
    }
    let concerns = |kinds: &[StateFileKind]| files.iter().any(|r| kinds.contains(&r.file));
    if undervolt_waits
        && concerns(&[
            StateFileKind::EverydayProfile,
            StateFileKind::CrashHistory,
            StateFileKind::StockCurve,
        ])
    {
        body.push("Undervolt is off until you turn it on again.".into());
    }
    if lost.iter().any(|r| r.file == StateFileKind::UpdateSettings) {
        body.push(
            "Install vetted updates automatically is off. Turn it on again on Updates.".into(),
        );
    }
    let kept: Vec<&str> = lost.iter().filter_map(|r| r.kept_as.as_deref()).collect();
    match kept.as_slice() {
        [] => {}
        [one] => body.push(format!("The old file is kept as {one}.")),
        many => body.push(format!("The old files are kept as {}.", joined(many))),
    }
    (sentence(&title), body.join(" "))
}

/// The kept file of the first loss, for **Open folder**.
fn kept_file(s: &DesktopStateSnapshot) -> Option<PathBuf> {
    let lost = s
        .file_recovery
        .iter()
        .find(|r| !r.restored && r.kept_as.is_some())?;
    let name = lost.kept_as.as_ref()?;
    let settings_dir = PathBuf::from(&s.settings_dir);
    let state_dir = || {
        std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
            .join("Millivolt")
            .join("state")
    };
    Some(
        match lost.file {
            StateFileKind::AppSettings | StateFileKind::GamingHours => settings_dir,
            StateFileKind::OverlayLayout => settings_dir.join("layouts"),
            StateFileKind::EverydayProfile
            | StateFileKind::CrashHistory
            | StateFileKind::StockCurve => state_dir(),
            StateFileKind::UpdateSettings => state_dir().join("components"),
        }
        .join(name),
    )
}

impl MainView {
    pub(crate) fn render_file_recovery(&self, cx: &mut Context<Self>) -> Option<Div> {
        let s = &self.snapshot;
        if s.file_recovery.is_empty() {
            return None;
        }
        let waits = s
            .service_state
            .as_ref()
            .is_some_and(|v| v.daily_paused && v.daily_profile.is_some());
        let (title, body) = message(&s.file_recovery, waits);
        let lost = s.file_recovery.iter().any(|r| !r.restored);
        let (accent, title_color) = if lost {
            (CORAL, CORAL_SOFT)
        } else {
            (AMBER, AMBER_TEXT)
        };
        Some(
            banner(accent)
                .child(banner_text(title, body, title_color))
                .children(kept_file(s).map(|path| {
                    button_sm(
                        "recovery-folder",
                        "Open folder",
                        Btn::Secondary,
                        true,
                        cx.listener(move |_, _, _, cx| cx.reveal_path(&path)),
                    )
                }))
                .child(button_sm(
                    "recovery-dismiss",
                    "Dismiss",
                    Btn::Secondary,
                    self.busy.is_none(),
                    cx.listener(|this, _, _, cx| {
                        this.run_action("recovery-dismiss", None, cx, |core| {
                            core.dismiss_file_recovery()
                        });
                    }),
                )),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(file: StateFileKind, restored: bool) -> FileRecovery {
        FileRecovery {
            file,
            problem: FileProblem::Damaged,
            restored,
            kept_as: Some("daily.json.damaged-1".into()),
        }
    }

    #[test]
    fn a_restored_profile_says_that_undervolt_is_off_only_while_it_is() {
        let files = [entry(StateFileKind::EverydayProfile, true)];
        let (title, body) = message(&files, true);
        assert_eq!(title, "Millivolt repaired a damaged file");
        assert_eq!(
            body,
            "Restored from a copy: your everyday profile. \
             Undervolt is off until you turn it on again."
        );
        assert!(!message(&files, false).1.contains("Undervolt"));
        // Damaged app settings never turn Undervolt off.
        let settings = [entry(StateFileKind::AppSettings, true)];
        assert!(!message(&settings, true).1.contains("Undervolt"));
    }

    #[test]
    fn a_loss_names_what_is_gone_and_the_kept_file() {
        let mut settings = entry(StateFileKind::AppSettings, false);
        settings.kept_as = Some("settings.json.damaged-1".into());
        let (title, body) = message(&[settings], false);
        assert_eq!(
            title,
            "Millivolt couldn’t read your settings and custom profiles"
        );
        assert_eq!(
            body,
            "This starts over. The old file is kept as settings.json.damaged-1."
        );
        let mut history = entry(StateFileKind::CrashHistory, false);
        history.kept_as = Some("journal.json.damaged-1".into());
        let both = [entry(StateFileKind::EverydayProfile, false), history];
        assert_eq!(
            message(&both, false).1,
            "These start over. The old files are kept as daily.json.damaged-1 and \
             journal.json.damaged-1."
        );
        let mut updates = entry(StateFileKind::UpdateSettings, false);
        updates.kept_as = None;
        let (_, body) = message(&[updates], false);
        assert!(body.contains("Install vetted updates automatically is off"));
    }

    #[test]
    fn several_files_share_one_message() {
        let files = [
            entry(StateFileKind::EverydayProfile, true),
            entry(StateFileKind::CrashHistory, true),
            entry(StateFileKind::OverlayLayout, true),
            entry(StateFileKind::OverlayLayout, true),
        ];
        assert!(
            message(&files, false)
                .1
                .contains("your everyday profile, the crash history and an overlay layout.")
        );
    }
}
