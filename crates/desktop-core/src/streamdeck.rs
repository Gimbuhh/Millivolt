//! Detect Stream Deck and open the installed plugin packages or starter profile.
//!
//! Stream Deck installs the package itself after its own confirmation dialog, upgrades in place
//! and silently skips the same or an older version (`docs/hardware-notes.md`, Stream Deck). The
//! installed version is read from the plugin's plain `manifest.json` in Stream Deck's folder.
//! Nothing here writes to Stream Deck's files.

use std::path::{Path, PathBuf};

use millivolt_shared::{compare_versions, display_version};
use serde::{Deserialize, Serialize};

/// The plugin's permanent ID (AGENTS.md decision log).
pub const PLUGIN_UUID: &str = "io.github.gimbuhh.millivolt";
/// The package the installer puts next to `millivolt.exe`.
pub const PLUGIN_PACKAGE_FILE: &str = "io.github.gimbuhh.millivolt.streamDeckPlugin";
/// Only these installed files can be opened from the Stream Deck controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamDeckFile {
    Plugin,
    PluginWithProfile,
    Profile,
}

impl StreamDeckFile {
    fn name(self) -> &'static str {
        match self {
            Self::Plugin => PLUGIN_PACKAGE_FILE,
            Self::PluginWithProfile => "Millivolt-MK2.streamDeckPlugin",
            Self::Profile => "Millivolt.streamDeckProfile",
        }
    }

    fn path(self) -> Option<PathBuf> {
        let path = std::env::current_exe().ok()?.parent()?.join(self.name());
        path.is_file().then_some(path)
    }

    pub(crate) fn open(self) -> Result<(), String> {
        let path = self
            .path()
            .ok_or_else(|| format!("This build doesn't include {}", self.name()))?;
        let extension = if self == Self::Profile {
            ".streamDeckProfile"
        } else {
            ".streamDeckPlugin"
        };
        if !opens_in_stream_deck(extension) {
            return Err(format!(
                "Set Stream Deck as the default app for {extension} files"
            ));
        }
        millivolt_win32::shell::open_with_associated_app(&path)
            .map_err(|e| format!("Couldn't open {} with Stream Deck: {e}", self.name()))
    }
}

/// Elgato's download page, offered when Stream Deck isn't installed.
pub const STREAM_DECK_DOWNLOAD_URL: &str = "https://www.elgato.com/downloads";

/// What Millivolt knows about Stream Deck on this PC.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamDeckStatus {
    /// Windows opens `.streamDeckPlugin` files with Stream Deck.
    pub app_installed: bool,
    /// Version of the Millivolt plugin in Stream Deck, shown normalised ("1.1.0").
    pub plugin_version: Option<String>,
    /// Version of the plugin bundled with this Millivolt; `None` when no package is bundled
    /// (a development build).
    pub bundled_version: Option<String>,
}

/// What the **Stream Deck** rows offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamDeckOffer {
    /// Stream Deck isn't installed: link to Elgato's download page.
    GetStreamDeck,
    /// First install, with or without the starter profile.
    Add,
    /// The plugin in Stream Deck is older than the bundled one.
    Update,
    UpToDate,
    /// No package to offer (a development build without the plugin).
    NotBundled,
}

impl StreamDeckStatus {
    pub fn profile_action(&self) -> Option<StreamDeckFile> {
        match self.offer() {
            StreamDeckOffer::Add => Some(StreamDeckFile::PluginWithProfile),
            StreamDeckOffer::Update | StreamDeckOffer::UpToDate => Some(StreamDeckFile::Profile),
            _ => None,
        }
    }

    pub fn offer(&self) -> StreamDeckOffer {
        if !self.app_installed {
            return StreamDeckOffer::GetStreamDeck;
        }
        match (&self.plugin_version, &self.bundled_version) {
            (_, None) => StreamDeckOffer::NotBundled,
            (None, Some(_)) => StreamDeckOffer::Add,
            (Some(installed), Some(bundled)) => {
                if compare_versions(installed, bundled).is_lt() {
                    StreamDeckOffer::Update
                } else {
                    StreamDeckOffer::UpToDate
                }
            }
        }
    }
}

/// `%APPDATA%\Elgato\StreamDeck\Plugins\<UUID>.sdPlugin\manifest.json` → its `Version`.
pub fn installed_plugin_version(roaming_appdata: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct Manifest {
        #[serde(rename = "Version")]
        version: String,
    }
    let path = roaming_appdata
        .join("Elgato")
        .join("StreamDeck")
        .join("Plugins")
        .join(format!("{PLUGIN_UUID}.sdPlugin"))
        .join("manifest.json");
    let text = std::fs::read_to_string(path).ok()?;
    let manifest: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let v = manifest.version.trim();
    (!v.is_empty()).then(|| display_version(v).to_string())
}

// The same four-part version is embedded in both packages by build.mjs.
const PLUGIN_VERSION: &str = include_str!("../../../apps/streamdeck-plugin/version.txt");

/// Check the file association before handing a package or profile to Windows.
fn opens_in_stream_deck(extension: &str) -> bool {
    millivolt_win32::shell::associated_executable(extension).is_some_and(|exe| {
        exe.is_file()
            && exe
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("StreamDeck.exe"))
    })
}

/// Look at this PC now (a registry query and one small file read).
pub fn detect() -> StreamDeckStatus {
    let package = StreamDeckFile::Plugin.path();
    StreamDeckStatus {
        app_installed: opens_in_stream_deck(".streamDeckPlugin"),
        plugin_version: std::env::var_os("APPDATA")
            .and_then(|appdata| installed_plugin_version(Path::new(&appdata))),
        bundled_version: package.map(|_| display_version(PLUGIN_VERSION.trim()).to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(app: bool, installed: Option<&str>, bundled: Option<&str>) -> StreamDeckStatus {
        StreamDeckStatus {
            app_installed: app,
            plugin_version: installed.map(String::from),
            bundled_version: bundled.map(String::from),
        }
    }

    #[test]
    fn only_a_fresh_install_offers_the_combined_package() {
        use StreamDeckFile::*;
        assert_eq!(status(false, None, Some("1")).profile_action(), None);
        assert_eq!(status(true, None, None).profile_action(), None);
        assert_eq!(
            status(true, None, Some("1")).profile_action(),
            Some(PluginWithProfile)
        );
        for v in ["1", "2", "3"] {
            assert_eq!(
                status(true, Some(v), Some("2")).profile_action(),
                Some(Profile)
            );
        }
    }

    #[test]
    fn offers_follow_what_is_installed() {
        use StreamDeckOffer::*;
        assert_eq!(status(false, None, Some("1.1.0")).offer(), GetStreamDeck);
        assert_eq!(status(true, None, Some("1.1.0")).offer(), Add);
        assert_eq!(status(true, Some("1.1.0"), Some("1.2.0")).offer(), Update);
        assert_eq!(status(true, Some("1.1.0"), Some("1.1.0")).offer(), UpToDate);
        assert_eq!(status(true, Some("1.0.0"), Some("1.0.0.2")).offer(), Update);
        // Stream Deck won't replace a higher preview with the first public version.
        assert_eq!(
            status(true, Some("1.0.0.12"), Some("1.0.0")).offer(),
            UpToDate
        );
        // A newer plugin than this Millivolt's can't be downgraded by opening ours.
        assert_eq!(status(true, Some("1.3.0"), Some("1.1.0")).offer(), UpToDate);
        assert_eq!(status(true, None, None).offer(), NotBundled);
    }

    #[test]
    fn reads_the_installed_plugin_version_from_its_manifest() {
        let dir =
            std::env::temp_dir().join(format!("millivolt-streamdeck-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(installed_plugin_version(&dir), None);

        let plugin = dir
            .join("Elgato")
            .join("StreamDeck")
            .join("Plugins")
            .join(format!("{PLUGIN_UUID}.sdPlugin"));
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(
            plugin.join("manifest.json"),
            "\u{feff}{\"Name\":\"Millivolt\",\"Version\":\"1.1.0.0\"}",
        )
        .unwrap();
        assert_eq!(installed_plugin_version(&dir).as_deref(), Some("1.1.0"));

        // A Marketplace-style encrypted manifest isn't JSON: treated as unknown.
        std::fs::write(plugin.join("manifest.json"), "ELGATO\u{1}\u{2}").unwrap();
        assert_eq!(installed_plugin_version(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
