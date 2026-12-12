//! Card families of the vetted presets: the list, a best guess for the detected GPU, and a
//! short label. Shared by the Tuning page and the WebSocket API's profile list.

use crate::core::VettedPresetDto;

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
}
