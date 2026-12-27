//! Components & Updates page: the signed manifest, Millivolt's own
//! update, the vetted external components, and Stream Deck setup.
//!
//! Every action is a typed request to `hw-service`; progress arrives through the regular ~1 Hz
//! `GetState` poll (no extra timers on this page).

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use millivolt_desktop_core::core::AppInstallerLaunch;
use millivolt_desktop_core::streamdeck::{
    STREAM_DECK_DOWNLOAD_URL, StreamDeckFile, StreamDeckOffer, StreamDeckStatus,
};
use millivolt_shared::{
    ComponentActivity, ComponentId, ComponentOperation, ComponentState, ComponentStatus,
    ComponentsOverview, InstallPhase, ManifestSource, compare_versions, display_version,
};

use crate::theme::{AMBER, AMBER_TEXT, CORAL, CORAL_SOFT, SLATE, c, cyan, faint, mint, muted};
use crate::view::MainView;
use crate::widgets::{
    Btn, badge, banner, banner_text, button_sm, grouped, page_header, row, section_label, switch,
};

/// Components the service installs, in display order (the app has its own section).
const SERVICE_COMPONENTS: [ComponentId; 4] = [
    ComponentId::SimpleNvidiaUndervolt,
    ComponentId::PresentMonService,
    ComponentId::PawnIoDriver,
    ComponentId::PawnIoModules,
];

/// The Stream Deck row's subtitle: what the plugin is, plus what Millivolt found.
fn stream_deck_subtitle(status: &StreamDeckStatus) -> String {
    let what = purpose(ComponentId::StreamDeckPlugin);
    match (
        status.offer(),
        &status.plugin_version,
        &status.bundled_version,
    ) {
        (StreamDeckOffer::GetStreamDeck, _, _) => format!("{what} Stream Deck isn’t installed."),
        (StreamDeckOffer::Update, Some(installed), Some(bundled)) => {
            format!("{what} Installed {installed} · Available {bundled}")
        }
        (_, Some(installed), _) => format!("{what} Version {installed}"),
        _ => what.to_string(),
    }
}

fn purpose(id: ComponentId) -> &'static str {
    match id {
        ComponentId::SimpleNvidiaUndervolt => "Applies undervolt curves to your graphics card.",
        ComponentId::PresentMonService => {
            "Intel's frame-time service behind FPS and the frame graph."
        }
        ComponentId::PawnIoDriver => {
            "Optional signed driver for CPU temperature and power. Some games block third-party drivers. Tuning only does not disable PawnIO."
        }
        ComponentId::PawnIoModules => "Signed CPU sensor modules the PawnIO driver loads.",
        ComponentId::MillivoltApp => "This app, the service, overlay and command-line tool.",
        ComponentId::StreamDeckPlugin => "Keys and dials for Elgato Stream Deck.",
    }
}

/// Download size of **Install PawnIO CPU sensors** (driver setup plus modules), if both are known.
fn cpu_sensors_bytes(ov: &ComponentsOverview) -> Option<u64> {
    let driver = ov.status(ComponentId::PawnIoDriver)?.download_bytes?;
    let modules = ov.status(ComponentId::PawnIoModules)?.download_bytes?;
    Some(driver + modules)
}

/// The modules row offers **Install PawnIO CPU sensors** (driver, then modules) instead of its
/// own Install while the PawnIO driver isn't installed: the modules can't load without it.
fn offers_cpu_sensors_install(ov: &ComponentsOverview, id: ComponentId) -> bool {
    id == ComponentId::PawnIoModules
        && !ov.cpu_sensors_after_restart
        && ov
            .status(ComponentId::PawnIoDriver)
            .is_some_and(|d| d.installed_version.is_none() && d.vetted_version.is_some())
}

fn megabytes(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

fn phase_text(a: &ComponentActivity) -> String {
    match a.phase {
        InstallPhase::FetchingManifest => "Checking for updates…".into(),
        InstallPhase::Downloading => match a.bytes_total {
            Some(total) if total > 0 => format!(
                "Downloading {}%",
                (a.bytes_done.saturating_mul(100) / total).min(100)
            ),
            _ => "Downloading…".into(),
        },
        InstallPhase::Verifying => "Verifying…".into(),
        InstallPhase::StoppingDependants => "Pausing sensors…".into(),
        InstallPhase::Installing => "Installing…".into(),
        InstallPhase::SmokeTest => "Testing…".into(),
        InstallPhase::RollingBack => "Rolling back…".into(),
        InstallPhase::Removing => "Removing…".into(),
        InstallPhase::Finalizing => "Finishing…".into(),
    }
}

/// Status pill for a row.
fn state_badge(status: &ComponentStatus) -> Div {
    match &status.state {
        ComponentState::UpToDate => badge("Up to date", mint()),
        ComponentState::UpdateAvailable => badge("Update available", cyan()),
        ComponentState::NotInstalled => badge("Not installed", SLATE),
        ComponentState::NewerThanVetted => badge("Newer than vetted", AMBER),
        ComponentState::NotInManifest => badge("Not vetted yet", SLATE),
        ComponentState::RequiresNewerMillivolt { .. } => badge("Needs newer Millivolt", AMBER),
        ComponentState::Unhealthy { .. } => badge("Needs attention", CORAL),
        ComponentState::ManagedByDesktop => badge("Desktop app", SLATE),
    }
}

fn version_line(status: &ComponentStatus) -> String {
    // Millivolt's own versions read "v1.1.0", as on its releases, so they need no "Version" in
    // front. Other software keeps its own style ("Version 2.6.1").
    let app = status.id == ComponentId::MillivoltApp;
    let shown = |v: &str| {
        let v = display_version(v);
        if app { format!("v{v}") } else { v.to_string() }
    };
    let installed = status.installed_version.as_deref();
    let vetted = status.vetted_version.as_deref();
    let mut line = match (&status.state, installed, vetted) {
        (ComponentState::Unhealthy { reason }, _, _) => reason.clone(),
        (ComponentState::RequiresNewerMillivolt { min_version }, _, Some(v)) => {
            format!("{} needs Millivolt v{min_version} or newer", shown(v))
        }
        // Same comparison as the service's state (`2.6.1.0` equals `2.6.1`).
        (_, Some(i), Some(v)) if compare_versions(i, v).is_ne() => {
            format!("Installed {} · vetted {}", shown(i), shown(v))
        }
        (_, Some(i), _) if app => shown(i),
        (_, Some(i), _) => format!("Version {}", shown(i)),
        (_, None, Some(v)) if app => format!("Vetted {}", shown(v)),
        (_, None, Some(v)) => format!("Vetted version {}", shown(v)),
        (_, None, None) => "No vetted version yet".into(),
    };
    if let Some(prev) = &status.rollback_version {
        line.push_str(&format!(" · {} kept for rollback", shown(prev)));
    }
    line
}

/// A PawnIO driver change that replaces the installed driver for every app that uses it. PawnIO
/// setup refuses to install over any installed version, so the service uninstalls it first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PawnIoChange {
    Update,
    Repair,
    RollBack,
}

impl PawnIoChange {
    fn verb(self) -> &'static str {
        match self {
            PawnIoChange::Update => "Update",
            PawnIoChange::Repair => "Repair",
            PawnIoChange::RollBack => "Roll back",
        }
    }
}

/// The confirmation's title and body for replacing PawnIO `installed` with `target`.
fn pawnio_change_text(change: PawnIoChange, installed: &str, target: &str) -> (String, String) {
    let installed = display_version(installed);
    let what = if change == PawnIoChange::Repair {
        format!("Millivolt uninstalls PawnIO {installed} and installs it again.")
    } else {
        format!("Millivolt uninstalls PawnIO {installed}, then installs PawnIO {target}.")
    };
    (
        format!("{} PawnIO?", change.verb()),
        format!(
            "{what} Other apps that use PawnIO, such as fan control apps, use the new installation \
             too. Windows may need a restart to finish."
        ),
    )
}

/// Title of a failed component operation, as the Updates page shows it.
fn failure_title(operation: ComponentOperation, component: Option<ComponentId>) -> String {
    match (operation, component) {
        (ComponentOperation::Remove, Some(id)) => format!("{} wasn’t removed", id.display_name()),
        (ComponentOperation::InstallCpuSensors, _) => "CPU sensors weren’t installed".into(),
        _ => "The last update didn’t finish".into(),
    }
}

impl MainView {
    /// Whether the PawnIO driver is installed, as the service last reported it. Tuning only
    /// leaves the driver in place, so the pages that offer Tuning only say so when it is.
    pub fn pawnio_driver_installed(&self) -> bool {
        self.snapshot
            .components
            .as_ref()
            .and_then(|ov| ov.status(ComponentId::PawnIoDriver))
            .is_some_and(|st| st.installed_version.is_some())
    }

    /// Fetch the overview when the page opens (off the UI thread; no busy state), and check for
    /// a newer signed list if the last check is over an hour old. The result arrives as a
    /// `ComponentsChanged` event.
    pub fn load_components(&mut self, _cx: &mut Context<Self>) {
        self.core.refresh_manifest_if_due_in_background();
    }

    fn set_auto_update(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.run_action("component", None, cx, move |core| {
            core.set_auto_update(enabled)
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
    }

    fn install_cpu_sensors(&mut self, cx: &mut Context<Self>) {
        self.run_action("component", None, cx, |core| {
            core.install_cpu_sensors()
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
    }

    fn component_action(&mut self, id: ComponentId, rollback: bool, cx: &mut Context<Self>) {
        self.run_action("component", None, cx, move |core| {
            let r = if rollback {
                core.rollback_component(id)
            } else {
                core.install_component(id)
            };
            r.map(|_| ()).map_err(|e| e.to_string())
        });
    }

    /// Uninstall a component after the user confirmed it (`confirm_remove`).
    fn remove_component(&mut self, id: ComponentId, cx: &mut Context<Self>) {
        self.confirm_remove = None;
        self.run_action("component", None, cx, move |core| {
            core.remove_component(id)
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
    }

    fn install_downloaded_app(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("app-installer");
        self.toast_error = None;
        cx.notify();
        let core = std::sync::Arc::clone(&self.core);
        let task = cx.background_spawn(async move { core.launch_staged_app_installer() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(AppInstallerLaunch::Started) => {
                        // The installer replaces our files; leave the tray so it can.
                        this.flush_window_bounds();
                        this.core.shutdown();
                        cx.quit();
                    }
                    Ok(AppInstallerLaunch::Simulated) => {
                        this.show_notice("Demo mode: the installer was not started", cx);
                    }
                    Err(err) => this.toast_error = Some(err),
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    pub fn render_components(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let mut page = div().flex().flex_col().child(page_header("Updates"));

        if !s.service_connected {
            let (_, title, body) = crate::widgets::service_unavailable_text(s);
            let body = if s.service_protocol_mismatch.is_some() {
                body
            } else {
                "Updates are installed by the Millivolt service. Start it (or reinstall \
                 Millivolt) and come back to this page."
                    .into()
            };
            return page.child(
                banner(CORAL)
                    .mt(px(16.))
                    .child(banner_text(title, body, CORAL_SOFT)),
            );
        }
        let Some(ov) = s.components.clone() else {
            let text = s
                .components_error
                .clone()
                .unwrap_or_else(|| "Loading…".into());
            return page.child(div().mt(px(16.)).text_color(c(muted())).child(text));
        };

        page = page.children(self.render_component_banners(&ov, cx));
        page.child(section_label("Verified versions"))
            .child(self.render_manifest(&ov, cx))
            .child(crate::alpine::paired(
                self.split_tuning,
                crate::alpine::section(
                    section_label("Millivolt"),
                    self.render_app_row(&ov, cx).justify_center(),
                    "app-update",
                ),
                crate::alpine::section(
                    section_label("Stream Deck"),
                    grouped(self.stream_deck_rows(false, cx)).justify_center(),
                    "plugin-update",
                ),
            ))
            .child(section_label("Components"))
            .child(grouped(
                SERVICE_COMPONENTS
                    .iter()
                    .filter_map(|id| ov.status(*id))
                    .map(|st| self.render_component_row(st, &ov, cx))
                    .collect(),
            ))
            .children(self.render_remove_confirmation(&ov, cx))
            .children(self.render_pawnio_confirmation(&ov, cx))
            .child(
                div()
                    .mt(px(18.))
                    .mx(px(1.))
                    .text_size(px(11.5))
                    .text_color(c(faint()))
                    .child(
                        "Downloads come from GitHub over HTTPS. Each file is checked against the \
                         SHA-256 in Millivolt's signed list (and the publisher's signature where \
                         it has one) before anything runs.",
                    ),
            )
    }

    pub(crate) fn stream_deck_rows(
        &mut self,
        settings: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let status = &self.snapshot.stream_deck;
        let action = status.profile_action();
        let mut rows = vec![
            row(
                if settings {
                    "Plugin"
                } else {
                    "Stream Deck plugin"
                },
                Some(stream_deck_subtitle(status).into()),
                self.render_stream_deck_control(settings, cx),
            )
            .into_any_element(),
        ];
        if let Some(file) = action {
            let combined = file == StreamDeckFile::PluginWithProfile;
            rows.push(
                row(
                    "Millivolt starter profile (MK.2)",
                    Some(
                        "Seven sensor keys and a key for Favorite 1 or Stock if unassigned.".into(),
                    ),
                    button_sm(
                        "stream-deck-profile",
                        if combined {
                            "Plugin + profile"
                        } else {
                            "Import profile"
                        },
                        Btn::Secondary,
                        self.busy.is_none(),
                        cx.listener(move |this, _, _, cx| {
                            this.run_action(
                                "stream-deck",
                                combined.then_some("Click Install in Stream Deck to finish"),
                                cx,
                                move |core| core.open_stream_deck_file(file),
                            );
                        }),
                    ),
                )
                .into_any_element(),
            );
        }
        rows
    }

    /// Badge and button for the Stream Deck plugin (Updates page, and Settings with
    /// `show_connected`, where a connected plugin shows "N connected").
    fn render_stream_deck_control(&mut self, show_connected: bool, cx: &mut Context<Self>) -> Div {
        let status = &self.snapshot.stream_deck;
        let idle = self.busy.is_none();
        let mut controls = div().flex().items_center().gap(px(8.));
        let add = |label: &'static str, cx: &mut Context<Self>| {
            button_sm(
                "add-to-stream-deck",
                label,
                Btn::Primary,
                idle,
                cx.listener(|this, _, _, cx| {
                    this.run_action(
                        "stream-deck",
                        Some("Click Install in Stream Deck to finish"),
                        cx,
                        |core| core.open_stream_deck_file(StreamDeckFile::Plugin),
                    );
                }),
            )
        };
        match status.offer() {
            StreamDeckOffer::GetStreamDeck => {
                controls = controls.child(button_sm(
                    "get-stream-deck",
                    "Get Stream Deck",
                    Btn::Secondary,
                    true,
                    |_, _, cx| cx.open_url(STREAM_DECK_DOWNLOAD_URL),
                ));
            }
            StreamDeckOffer::Add => controls = controls.child(add("Plugin only", cx)),
            StreamDeckOffer::Update => {
                controls = controls
                    .child(badge("Update available", cyan()))
                    .child(add("Update in Stream Deck", cx));
            }
            StreamDeckOffer::UpToDate => {
                let clients = self.snapshot.ws_client_count;
                controls = controls.child(if show_connected && clients > 0 {
                    badge(format!("{clients} connected"), mint())
                } else {
                    badge("Up to date", mint())
                });
            }
            StreamDeckOffer::NotBundled => {
                controls = controls.child(badge("Not in this build", SLATE));
            }
        }
        controls
    }

    fn render_component_banners(
        &mut self,
        ov: &ComponentsOverview,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if ov.pending_reboot {
            out.push(
                banner(AMBER)
                    .mt(px(16.))
                    .child(banner_text(
                        "Restart Windows to finish",
                        "A component change needs a restart to take effect.",
                        AMBER_TEXT,
                    ))
                    .into_any_element(),
            );
        }
        if let Some(app) = &ov.staged_app_installer {
            let can = self.busy.is_none() && ov.activity.is_none();
            out.push(
                banner(cyan())
                    .mt(px(16.))
                    .child(banner_text(
                        format!("Millivolt v{} is ready to install", app.version),
                        "Downloaded and verified. Windows asks for permission, then Millivolt \
                         closes while the installer runs.",
                        crate::theme::text_strong(),
                    ))
                    .child(button_sm(
                        "app-install-now",
                        "Install now",
                        Btn::Primary,
                        can,
                        cx.listener(|this, _, _, cx| this.install_downloaded_app(cx)),
                    ))
                    .into_any_element(),
            );
        }
        // A failed check for updates is shown on the list row instead (`render_manifest`):
        // nothing was installed or changed, so it isn't an update that "didn't finish".
        // A failure of a listed component shows under its row instead (`row_failure`), where
        // the user just clicked.
        if let Some(out_msg) = ov.last_outcome.as_ref().filter(|o| {
            !o.success
                && o.operation != ComponentOperation::RefreshManifest
                && !o
                    .component
                    .is_some_and(|id| SERVICE_COMPONENTS.contains(&id))
        }) {
            let title = failure_title(out_msg.operation, out_msg.component);
            out.push(
                banner(CORAL)
                    .mt(px(16.))
                    .child(banner_text(title, out_msg.message.clone(), CORAL_SOFT))
                    .into_any_element(),
            );
        }
        out
    }

    /// Asks before **Remove** runs, right under the component list, and says what stops working.
    fn render_remove_confirmation(
        &mut self,
        ov: &ComponentsOverview,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = self.confirm_remove?;
        // Gone already (removed elsewhere) or an operation started meanwhile: nothing to confirm.
        if ov.status(id).is_none_or(|s| s.installed_version.is_none()) {
            return None;
        }
        let can = self.busy.is_none() && ov.activity.is_none();
        Some(
            banner(CORAL)
                .mt(px(10.))
                .child(banner_text(
                    format!("Remove {}?", id.display_name()),
                    remove_consequences(id),
                    CORAL_SOFT,
                ))
                .child(button_sm(
                    "component-remove-cancel",
                    "Cancel",
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.confirm_remove = None;
                        cx.notify();
                    }),
                ))
                .child(button_sm(
                    "component-remove-confirm",
                    "Remove",
                    Btn::Danger,
                    can,
                    cx.listener(move |this, _, _, cx| this.remove_component(id, cx)),
                ))
                .into_any_element(),
        )
    }

    /// Asks before the PawnIO driver is replaced, right under the component list: every app
    /// that uses PawnIO gets the new installation.
    fn render_pawnio_confirmation(
        &mut self,
        ov: &ComponentsOverview,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let change = self.confirm_pawnio?;
        let st = ov.status(ComponentId::PawnIoDriver)?;
        let installed = st.installed_version.as_deref()?;
        let target = match change {
            PawnIoChange::RollBack => st.rollback_version.as_deref()?,
            _ => st.vetted_version.as_deref()?,
        };
        let (title, body) = pawnio_change_text(change, installed, target);
        let can = self.busy.is_none() && ov.activity.is_none();
        Some(
            banner(AMBER)
                .mt(px(10.))
                .child(banner_text(title, body, AMBER_TEXT))
                .child(button_sm(
                    "pawnio-change-cancel",
                    "Cancel",
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.confirm_pawnio = None;
                        cx.notify();
                    }),
                ))
                .child(button_sm(
                    "pawnio-change-confirm",
                    change.verb(),
                    Btn::Primary,
                    can,
                    cx.listener(move |this, _, _, cx| {
                        this.confirm_pawnio = None;
                        this.component_action(
                            ComponentId::PawnIoDriver,
                            change == PawnIoChange::RollBack,
                            cx,
                        );
                    }),
                ))
                .into_any_element(),
        )
    }

    fn render_manifest(&mut self, ov: &ComponentsOverview, cx: &mut Context<Self>) -> Div {
        let checking = ov
            .activity
            .as_ref()
            .is_some_and(|a| a.operation == ComponentOperation::RefreshManifest);
        let can = self.busy.is_none() && ov.activity.is_none();
        let check = button_sm(
            "manifest-refresh",
            if checking {
                "Checking…"
            } else {
                "Check for updates"
            },
            Btn::Secondary,
            can,
            cx.listener(|this, _, _, cx| {
                this.run_action("component", None, cx, |core| {
                    core.refresh_component_manifest()
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                });
            }),
        );
        let (title, subtitle, chips): (SharedString, SharedString, Div) = match &ov.manifest {
            Some(m) => {
                let source = match m.source {
                    ManifestSource::Bundled => "came with this install",
                    ManifestSource::Downloaded => "from Millivolt's GitHub Releases",
                };
                let date = m.published_at.split('T').next().unwrap_or(&m.published_at);
                let mut chips = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(badge("Signature verified", mint()));
                if m.signing_key_is_dev {
                    chips = chips.child(badge("Dev key", AMBER));
                }
                let mut subtitle = format!("Published {date}, {source}");
                if let Some(failed) = failed_refresh(ov) {
                    subtitle.push_str(&format!(". Couldn’t check for a newer list: {failed}"));
                }
                (
                    format!("Vetted list v{}", m.manifest_version).into(),
                    subtitle.into(),
                    chips,
                )
            }
            None => (
                "No verified list yet".into(),
                ov.manifest_error
                    .clone()
                    .or_else(|| failed_refresh(ov).map(str::to_string))
                    .unwrap_or_else(|| "Check for updates to download it.".into())
                    .into(),
                div().child(badge("Not verified", CORAL)),
            ),
        };
        let auto = ov.auto_update;
        grouped(vec![
            row(
                title,
                Some(subtitle),
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(chips)
                    .child(check),
            )
            .into_any_element(),
            row(
                "Install vetted updates automatically",
                Some(
                    "Undervolt tool and CPU sensor module updates install by themselves, and a \
                     new Millivolt version is downloaded for you. Millivolt checks when Windows \
                     starts, when you sign in and when the PC wakes, at most once an hour. \
                     PresentMon and the PawnIO driver always wait for your click. When this is \
                     off, Millivolt checks only when you click Check for updates."
                        .into(),
                ),
                switch(
                    "auto-update",
                    auto,
                    self.busy.is_none(),
                    cx.listener(move |this, _, _, cx| this.set_auto_update(!auto, cx)),
                ),
            )
            .into_any_element(),
        ])
    }

    fn render_app_row(&mut self, ov: &ComponentsOverview, cx: &mut Context<Self>) -> Div {
        let Some(st) = ov.status(ComponentId::MillivoltApp) else {
            return grouped(vec![
                row(
                    "Millivolt",
                    Some(format!("v{}", ov.service_version).into()),
                    badge("Up to date", mint()),
                )
                .into_any_element(),
            ]);
        };
        let staged = ov.staged_app_installer.is_some();
        let control: AnyElement = if let Some(a) = ov
            .activity
            .as_ref()
            .filter(|a| a.component == Some(ComponentId::MillivoltApp))
        {
            progress(a).into_any_element()
        } else if st.state == ComponentState::UpdateAvailable && !staged {
            let label = match st.download_bytes {
                Some(b) => format!(
                    "Download {} ({})",
                    st.vetted_version.clone().unwrap_or_default(),
                    megabytes(b)
                ),
                None => "Download update".into(),
            };
            button_sm(
                "app-download",
                label,
                Btn::Primary,
                self.busy.is_none() && ov.activity.is_none(),
                cx.listener(|this, _, _, cx| {
                    this.component_action(ComponentId::MillivoltApp, false, cx)
                }),
            )
            .into_any_element()
        } else if staged {
            badge("Ready to install", cyan()).into_any_element()
        } else {
            state_badge(st).into_any_element()
        };
        grouped(vec![
            row("Millivolt", Some(version_line(st).into()), control).into_any_element(),
        ])
    }

    fn render_component_row(
        &mut self,
        st: &ComponentStatus,
        ov: &ComponentsOverview,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = st.id;
        let idle = self.busy.is_none() && ov.activity.is_none();
        let mut controls = div().flex().items_center().gap(px(8.));
        let waiting_for_restart = id == ComponentId::PawnIoModules && ov.cpu_sensors_after_restart;
        if let Some(a) = ov.activity.as_ref().filter(|a| a.component == Some(id)) {
            controls = controls.child(progress(a));
        } else if waiting_for_restart {
            controls = controls.child(badge("After restart", AMBER));
        } else if offers_cpu_sensors_install(ov, id) {
            controls = controls.child(state_badge(st));
            let label = match cpu_sensors_bytes(ov) {
                Some(b) => format!("Install PawnIO CPU sensors · {}", megabytes(b)),
                None => "Install PawnIO CPU sensors".into(),
            };
            controls = controls.child(button_sm(
                "install-cpu-sensors",
                label,
                Btn::Primary,
                idle,
                cx.listener(|this, _, _, cx| this.install_cpu_sensors(cx)),
            ));
        } else {
            controls = controls.child(state_badge(st));
            // When the kept copy *is* the vetted update, "Update" alone says it.
            let rollback = st.rollback_version.clone().filter(|prev| {
                !(st.state == ComponentState::UpdateAvailable
                    && st.vetted_version.as_deref() == Some(prev.as_str()))
            });
            if id.removable() && st.installed_version.is_some() {
                controls = controls.child(button_sm(
                    ("component-remove", id as usize),
                    "Remove",
                    Btn::Secondary,
                    idle && self.confirm_remove != Some(id),
                    cx.listener(move |this, _, _, cx| {
                        this.confirm_remove = Some(id);
                        this.confirm_pawnio = None;
                        cx.notify();
                    }),
                ));
            }
            if let Some(prev) = rollback {
                controls = controls.child(button_sm(
                    ("component-rollback", id as usize),
                    format!("Roll back to {prev}"),
                    Btn::Secondary,
                    idle,
                    cx.listener(move |this, _, _, cx| {
                        if id == ComponentId::PawnIoDriver {
                            this.ask_pawnio(PawnIoChange::RollBack, cx);
                        } else {
                            this.component_action(id, true, cx);
                        }
                    }),
                ));
            }
            let install_label = match &st.state {
                ComponentState::NotInstalled => Some("Install"),
                ComponentState::UpdateAvailable => Some("Update"),
                ComponentState::Unhealthy { .. } if st.vetted_version.is_some() => Some("Repair"),
                _ => None,
            };
            // Replacing an installed PawnIO affects every app that uses it: ask first.
            let pawnio_change = (id == ComponentId::PawnIoDriver && st.installed_version.is_some())
                .then_some(match st.state {
                    ComponentState::UpdateAvailable => PawnIoChange::Update,
                    _ => PawnIoChange::Repair,
                });
            if let Some(label) = install_label {
                // Without a vetted driver to install alongside, say what is missing.
                let blocked_by_driver = id == ComponentId::PawnIoModules
                    && ov
                        .status(ComponentId::PawnIoDriver)
                        .is_some_and(|d| d.installed_version.is_none());
                let label = match (blocked_by_driver, st.download_bytes) {
                    (true, _) => "Install the PawnIO driver first".to_string(),
                    (false, Some(b)) => format!("{label} · {}", megabytes(b)),
                    (false, None) => label.to_string(),
                };
                controls = controls.child(button_sm(
                    ("component-install", id as usize),
                    label,
                    Btn::Primary,
                    idle && !blocked_by_driver && self.confirm_pawnio.is_none(),
                    cx.listener(move |this, _, _, cx| match pawnio_change {
                        Some(change) => this.ask_pawnio(change, cx),
                        None => this.component_action(id, false, cx),
                    }),
                ));
            }
        }
        let subtitle = if waiting_for_restart {
            format!(
                "{} They install by themselves once the PawnIO driver runs after you restart \
                 Windows.",
                purpose(id)
            )
        } else {
            format!("{} {}", purpose(id), version_line(st))
        };
        let row = row(id.display_name(), Some(subtitle.into()), controls);
        match row_failure(ov, id) {
            Some((title, message)) => div()
                .flex()
                .flex_col()
                .child(row)
                .child(
                    div()
                        .px(px(14.))
                        .pb(px(12.))
                        .text_size(px(12.))
                        .text_color(c(CORAL_SOFT))
                        .child(format!("{title}. {message}")),
                )
                .into_any_element(),
            None => row.into_any_element(),
        }
    }

    fn ask_pawnio(&mut self, change: PawnIoChange, cx: &mut Context<Self>) {
        self.confirm_pawnio = Some(change);
        self.confirm_remove = None;
        cx.notify();
    }
}

/// The last operation's failure, when it belongs on component `id`'s row: the title and the
/// service's message.
fn row_failure(ov: &ComponentsOverview, id: ComponentId) -> Option<(String, String)> {
    let out = ov.last_outcome.as_ref()?;
    (!out.success
        && out.component == Some(id)
        && out.operation != ComponentOperation::RefreshManifest)
        .then(|| {
            (
                failure_title(out.operation, out.component),
                out.message.clone(),
            )
        })
}

/// What stops working when a component is removed (the confirmation's body).
fn remove_consequences(id: ComponentId) -> &'static str {
    match id {
        ComponentId::PawnIoDriver => {
            "Removes the PawnIO driver and its modules. CPU temperature and power show as n/a; \
             usage and clock still work. Other apps that use PawnIO lose it too. You can install \
             it again from this page."
        }
        ComponentId::PawnIoModules => {
            "CPU temperature and power show as n/a until you install the modules again. The \
             PawnIO driver stays installed."
        }
        ComponentId::PresentMonService => {
            "FPS, frame times, the overlay's frame graph and game benchmarks stop working until \
             you install PresentMon again from this page."
        }
        _ => "",
    }
}

fn progress(a: &ComponentActivity) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(12.))
        .text_color(c(muted()))
        .child(div().size(px(7.)).rounded_full().bg(c(cyan())))
        .child(phase_text(a))
}

/// Message of the most recent check for updates, if that check failed.
/// Why the last check for a newer list failed (kept by the service until a check succeeds, so a
/// later automatic install doesn't hide it).
fn failed_refresh(ov: &ComponentsOverview) -> Option<&str> {
    ov.manifest.as_ref()?;
    ov.manifest_error.as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pawnio_change_text_names_both_versions_and_other_apps() {
        let (title, body) = pawnio_change_text(PawnIoChange::Update, "2.0.1.0", "2.2.0");
        assert_eq!(title, "Update PawnIO?");
        assert!(
            body.starts_with("Millivolt uninstalls PawnIO 2.0.1, then installs PawnIO 2.2.0."),
            "{body}"
        );
        assert!(body.contains("fan control apps"), "{body}");
        assert!(body.contains("restart"), "{body}");
        let (title, body) = pawnio_change_text(PawnIoChange::Repair, "2.2.0.0", "2.2.0");
        assert_eq!(title, "Repair PawnIO?");
        assert!(body.contains("installs it again"), "{body}");
        assert_eq!(
            pawnio_change_text(PawnIoChange::RollBack, "2.3.0.0", "2.2.0").0,
            "Roll back PawnIO?"
        );
    }

    #[test]
    fn a_failed_pawnio_update_shows_on_its_row_not_at_the_top() {
        let mut ov = pawnio_overview(Some("2.0.1.0"), false);
        ov.last_outcome = Some(millivolt_shared::ComponentOutcome {
            operation: ComponentOperation::Install,
            component: Some(ComponentId::PawnIoDriver),
            success: false,
            message: "PawnIO setup 2.2.0 declined".into(),
            finished_at_unix_s: 0,
        });
        let (title, message) = row_failure(&ov, ComponentId::PawnIoDriver).unwrap();
        assert_eq!(title, "The last update didn’t finish");
        assert_eq!(message, "PawnIO setup 2.2.0 declined");
        assert!(row_failure(&ov, ComponentId::PawnIoModules).is_none());
        // Success leaves the row alone.
        ov.last_outcome.as_mut().unwrap().success = true;
        assert!(row_failure(&ov, ComponentId::PawnIoDriver).is_none());
    }

    fn status(
        state: ComponentState,
        installed: Option<&str>,
        vetted: Option<&str>,
    ) -> ComponentStatus {
        ComponentStatus {
            id: ComponentId::PresentMonService,
            installed_version: installed.map(Into::into),
            vetted_version: vetted.map(Into::into),
            state,
            rollback_version: None,
            download_bytes: None,
        }
    }

    #[test]
    fn version_line_describes_each_state() {
        assert_eq!(
            version_line(&status(
                ComponentState::UpdateAvailable,
                Some("2.6.0"),
                Some("2.6.1")
            )),
            "Installed 2.6.0 · vetted 2.6.1"
        );
        assert_eq!(
            version_line(&status(ComponentState::NotInstalled, None, Some("2.2.0"))),
            "Vetted version 2.2.0"
        );
        // Windows reports four parts; an up-to-date component shows one version.
        assert_eq!(
            version_line(&status(
                ComponentState::UpToDate,
                Some("2.6.1.0"),
                Some("2.6.1")
            )),
            "Version 2.6.1"
        );
        assert_eq!(
            version_line(&status(
                ComponentState::UpdateAvailable,
                Some("2.2.0.0"),
                Some("2.3.0")
            )),
            "Installed 2.2.0 · vetted 2.3.0"
        );
        let mut s = status(ComponentState::UpToDate, Some("1.0.11"), Some("1.0.11"));
        s.rollback_version = Some("1.0.10".into());
        assert_eq!(
            version_line(&s),
            "Version 1.0.11 · 1.0.10 kept for rollback"
        );
        // Millivolt's own versions carry a "v".
        let mut app = status(
            ComponentState::UpdateAvailable,
            Some("1.0.1"),
            Some("1.1.0"),
        );
        app.id = ComponentId::MillivoltApp;
        assert_eq!(version_line(&app), "Installed v1.0.1 · vetted v1.1.0");
        app.state = ComponentState::UpToDate;
        app.installed_version = Some("1.1.0".into());
        app.rollback_version = Some("1.0.1".into());
        assert_eq!(version_line(&app), "v1.1.0 · v1.0.1 kept for rollback");
        // Windows' four-part form matches the vetted version.
        app.installed_version = Some("1.1.0.0".into());
        app.rollback_version = None;
        assert_eq!(version_line(&app), "v1.1.0");
    }

    fn pawnio_overview(driver: Option<&str>, after_restart: bool) -> ComponentsOverview {
        let row = |id, installed: Option<&str>, vetted: &str, bytes| ComponentStatus {
            id,
            installed_version: installed.map(Into::into),
            vetted_version: Some(vetted.into()),
            state: if installed.is_some() {
                ComponentState::UpToDate
            } else {
                ComponentState::NotInstalled
            },
            rollback_version: None,
            download_bytes: Some(bytes),
        };
        ComponentsOverview {
            service_version: "1.1.0".into(),
            manifest: None,
            manifest_error: None,
            components: vec![
                row(ComponentId::PawnIoDriver, driver, "2.2.0", 3_410_960),
                row(ComponentId::PawnIoModules, None, "0.2.12", 83_556),
            ],
            activity: None,
            last_outcome: None,
            pending_reboot: false,
            staged_app_installer: None,
            auto_update: true,
            last_checked_unix_s: None,
            cpu_sensors_after_restart: after_restart,
        }
    }

    #[test]
    fn modules_offer_the_cpu_sensors_install_while_the_driver_is_missing() {
        let ov = pawnio_overview(None, false);
        assert!(offers_cpu_sensors_install(&ov, ComponentId::PawnIoModules));
        assert!(!offers_cpu_sensors_install(&ov, ComponentId::PawnIoDriver));
        assert_eq!(cpu_sensors_bytes(&ov), Some(3_494_516));
        assert_eq!(megabytes(3_494_516), "3.5 MB");
        // With the driver installed the modules install on their own.
        assert!(!offers_cpu_sensors_install(
            &pawnio_overview(Some("2.2.0.0"), false),
            ComponentId::PawnIoModules
        ));
        // While the modules wait for a restart, nothing is offered again.
        assert!(!offers_cpu_sensors_install(
            &pawnio_overview(None, true),
            ComponentId::PawnIoModules
        ));
    }

    #[test]
    fn download_progress_is_a_percentage() {
        let a = ComponentActivity {
            operation: ComponentOperation::Install,
            component: Some(ComponentId::PresentMonService),
            phase: InstallPhase::Downloading,
            bytes_done: 50,
            bytes_total: Some(200),
            started_at_unix_s: 0,
        };
        assert_eq!(phase_text(&a), "Downloading 25%");
        assert_eq!(megabytes(169_701_376), "170 MB");
        assert_eq!(megabytes(3_410_960), "3.4 MB");
    }
}
