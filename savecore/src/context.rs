//! Everything an API call needs that comes from outside the request:
//! settings, game manifests, the Steam install and the process table.
//! Build one per command (CLI) or per refresh (desktop app).

use crate::{
    GameManifest,
    config::{self, Environment, Settings, SettingsOverrides},
    load_manifests,
    lock::BackupRootLock,
    process::{PlatformProcessProvider, ProcessProvider},
    stable::StableReadPolicy,
    steam::{self, SteamApp, SteamInstall},
};
use anyhow::bail;
use std::{fmt, sync::Arc, time::Duration};

const LOCK_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct Context {
    settings: Settings,
    manifests: Vec<GameManifest>,
    steam: SteamInstall,
    processes: Arc<dyn ProcessProvider>,
    stable_read: StableReadPolicy,
}

/// A manifest plus where Steam has it installed.
#[derive(Debug, Clone, Copy)]
pub struct Game<'a> {
    pub manifest: &'a GameManifest,
    pub steam_app: Option<&'a SteamApp>,
}

impl Game<'_> {
    /// False when the manifest names a Steam app that isn't installed.
    pub fn installed(&self) -> bool {
        self.steam_app.is_some() || self.manifest.steam_appid().is_none()
    }
}

impl Context {
    /// Resolves settings from the real environment and discovers Steam.
    pub fn load(overrides: SettingsOverrides) -> anyhow::Result<Self> {
        Self::load_with(overrides, &Environment::from_process())
    }

    pub fn load_with(overrides: SettingsOverrides, env: &Environment) -> anyhow::Result<Self> {
        let settings = config::resolve_settings(overrides, env)?;
        let steam = steam::discover(settings.steam_root_override.as_deref())?;
        Ok(Self {
            settings,
            manifests: load_manifests()?,
            steam,
            processes: Arc::new(PlatformProcessProvider),
            stable_read: StableReadPolicy::default(),
        })
    }

    pub fn with_process_provider(mut self, provider: impl ProcessProvider + 'static) -> Self {
        self.processes = Arc::new(provider);
        self
    }

    /// Timing for reading save files that may be changing.
    pub fn with_stable_read(mut self, policy: StableReadPolicy) -> Self {
        self.stable_read = policy;
        self
    }

    pub fn stable_read(&self) -> StableReadPolicy {
        self.stable_read
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn manifests(&self) -> &[GameManifest] {
        &self.manifests
    }

    pub fn steam(&self) -> &SteamInstall {
        &self.steam
    }

    pub fn processes(&self) -> &dyn ProcessProvider {
        self.processes.as_ref()
    }

    pub fn game(&self, slug: &str) -> anyhow::Result<Game<'_>> {
        let Some(manifest) = self.manifests.iter().find(|manifest| manifest.slug == slug) else {
            let known = self
                .manifests
                .iter()
                .map(|manifest| manifest.slug.as_str())
                .collect::<Vec<_>>();
            bail!("unknown game '{slug}'; known games: {}", known.join(", "));
        };
        Ok(Game {
            manifest,
            steam_app: manifest
                .steam_appid()
                .and_then(|appid| self.steam.apps.get(&appid)),
        })
    }

    pub(crate) fn lock_backup_root(&self) -> anyhow::Result<BackupRootLock> {
        BackupRootLock::acquire(&self.settings.backup_root, LOCK_TIMEOUT)
    }
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("settings", &self.settings)
            .field("manifests", &self.manifests.len())
            .field("steam_libraries", &self.steam.libraries)
            .finish_non_exhaustive()
    }
}
