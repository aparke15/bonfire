//! Everything an API call needs that comes from outside the request:
//! host facts, settings, game manifests, the Steam install, the process
//! table and the clock.
//! Build one per command (CLI) or per refresh (desktop app).

use crate::{
    GameManifest,
    clock::{Clock, SystemClock},
    config::{self, Environment, Settings, SettingsOverrides},
    manifest,
    memory::{MemoryProvider, PlatformMemoryProvider},
    process::{PlatformProcessProvider, ProcessProvider},
    quitout::{self, QuitoutPolicy},
    stable::StableReadPolicy,
    steam::{self, SteamApp, SteamInstall},
    store::{LockedSnapshotStore, SnapshotStore},
};
use anyhow::bail;
use chrono::{DateTime, Utc};
use std::{collections::HashSet, fmt, sync::Arc, time::Duration};

const LOCK_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct Context {
    /// Host facts: OS, environment variables, known folders, Steam roots.
    environment: Environment,
    settings: Settings,
    manifests: Vec<GameManifest>,
    /// Whether the user's manifest override file was found and applied.
    manifests_overridden: bool,
    steam: SteamInstall,
    processes: Arc<dyn ProcessProvider>,
    /// Game memory, for instant quitout.
    memory: Arc<dyn MemoryProvider>,
    clock: Arc<dyn Clock>,
    stable_read: StableReadPolicy,
    quitout: QuitoutPolicy,
    /// Where the running game keeps what quitout needs, once found.
    quitout_cache: quitout::Cache,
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
        let mut manifests = manifest::built_in()?;
        let override_path = settings
            .manifests_path
            .as_deref()
            .filter(|path| path.is_file());
        if let Some(path) = override_path {
            manifests = manifest::merge(manifests, manifest::load_override(path)?);
        }
        // Steam is asked only about the games in the manifests, the user's
        // own included.
        let appids = manifests
            .iter()
            .filter_map(GameManifest::steam_appid)
            .collect::<HashSet<_>>();
        let steam = match &settings.steam_root_override {
            Some(root) => steam::discover(std::slice::from_ref(root), &appids)?,
            None => steam::discover(&env.steam_roots, &appids)?,
        };
        Ok(Self {
            environment: env.clone(),
            manifests_overridden: override_path.is_some(),
            settings,
            manifests,
            steam,
            processes: Arc::new(PlatformProcessProvider),
            memory: Arc::new(PlatformMemoryProvider),
            clock: Arc::new(SystemClock),
            stable_read: StableReadPolicy::default(),
            quitout: QuitoutPolicy::default(),
            quitout_cache: quitout::Cache::default(),
        })
    }

    pub fn with_process_provider(mut self, provider: impl ProcessProvider + 'static) -> Self {
        self.processes = Arc::new(provider);
        self
    }

    /// Where instant quitout opens the game's memory.
    pub fn with_memory_provider(mut self, provider: impl MemoryProvider + 'static) -> Self {
        self.memory = Arc::new(provider);
        self.quitout_cache = quitout::Cache::default();
        self
    }

    /// Timing for a quickload that quits out first.
    pub fn with_quitout_policy(mut self, policy: QuitoutPolicy) -> Self {
        self.quitout = policy;
        self
    }

    /// Where [`Context::now`] reads the time.
    pub fn with_clock(mut self, clock: impl Clock + 'static) -> Self {
        self.clock = Arc::new(clock);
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

    pub fn quitout_policy(&self) -> QuitoutPolicy {
        self.quitout
    }

    pub fn memory(&self) -> &dyn MemoryProvider {
        self.memory.as_ref()
    }

    pub(crate) fn quitout_cache(&self) -> &quitout::Cache {
        &self.quitout_cache
    }

    /// The host facts this context was loaded with.
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn manifests(&self) -> &[GameManifest] {
        &self.manifests
    }

    /// True when the manifests include the user's override file
    /// ([`Settings::manifests_path`]).
    pub fn manifests_overridden(&self) -> bool {
        self.manifests_overridden
    }

    pub fn steam(&self) -> &SteamInstall {
        &self.steam
    }

    pub fn processes(&self) -> &dyn ProcessProvider {
        self.processes.as_ref()
    }

    /// The current time, from the context's clock.
    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    /// The Steam account configured for `game_slug` (`[steam_ids]`), if any.
    pub fn configured_steam_id64(&self, game_slug: &str) -> Option<&str> {
        self.settings.steam_ids.get(game_slug).map(String::as_str)
    }

    /// The Steam account a request for `game_slug` acts on: `explicit` when
    /// given, else the configured one.
    pub(crate) fn steam_id64_for(&self, game_slug: &str, explicit: Option<&str>) -> Option<String> {
        explicit
            .or_else(|| self.configured_steam_id64(game_slug))
            .map(str::to_string)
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

    /// Read access to the snapshots in the backup root.
    pub(crate) fn snapshots(&self) -> SnapshotStore<'_> {
        SnapshotStore::new(&self.settings.backup_root)
    }

    /// Locks the backup root for writing; the guard is the only way to
    /// write snapshots.
    pub(crate) fn lock_backup_root(&self) -> anyhow::Result<LockedSnapshotStore<'_>> {
        LockedSnapshotStore::acquire(&self.settings.backup_root, LOCK_TIMEOUT)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;
    use std::fs;

    fn load(fixture: &Fixture) -> anyhow::Result<Context> {
        Context::load_with(SettingsOverrides::default(), &fixture.environment())
    }

    fn write_override(fixture: &Fixture, json: &str) {
        fs::create_dir_all(fixture.dir.join("config")).unwrap();
        fs::write(fixture.dir.join("config/games.json"), json).unwrap();
    }

    fn slugs(manifests: &[GameManifest]) -> Vec<&str> {
        manifests.iter().map(|m| m.slug.as_str()).collect()
    }

    #[test]
    fn built_in_manifests_without_an_override_file() {
        let fixture = Fixture::ds3();
        let ctx = load(&fixture).unwrap();

        assert!(!ctx.manifests_overridden());
        assert_eq!(
            slugs(ctx.manifests()),
            slugs(&manifest::built_in().unwrap())
        );
    }

    #[test]
    fn override_file_replaces_by_slug_and_adds_games() {
        let fixture = Fixture::ds3();
        write_override(
            &fixture,
            r#"[
              {
                "name": "Dark Souls III (mine)",
                "slug": "ds3",
                "ids": { "steam": 374320, "proc": ["DarkSoulsIII.exe"] },
                "save_locations": {
                  "windows": [],
                  "linux": ["{steamLibrary}/compatdata/374320/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsIII/{steamId64Hex}"]
                },
                "patterns": ["*.sl2"],
                "notes": null
              },
              {
                "name": "Another Game",
                "slug": "another-game",
                "ids": null,
                "save_locations": { "windows": ["%AppData%/Another"], "linux": ["~/.another"] },
                "patterns": ["*.sav"],
                "notes": null
              }
            ]"#,
        );

        let ctx = load(&fixture).unwrap();

        assert!(ctx.manifests_overridden());
        let mut expected = slugs(&manifest::built_in().unwrap())
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>();
        expected.push("another-game".into());
        assert_eq!(slugs(ctx.manifests()), expected);
        let ds3 = ctx.game("ds3").unwrap();
        assert_eq!(ds3.manifest.name, "Dark Souls III (mine)");
        assert_eq!(ds3.manifest.patterns, ["*.sl2"]);
        assert_eq!(
            ctx.game("another-game").unwrap().manifest.name,
            "Another Game"
        );
    }

    #[test]
    fn steam_finds_a_game_only_the_override_file_names() {
        let fixture = Fixture::ds3();
        let steamapps = fixture.steam_root.join("steamapps");
        let app_manifest = |appid: u32, name: &str| {
            format!(
                "\"AppState\"\n{{\n  \"appid\" \"{appid}\"\n  \"name\" \"{name}\"\n  \"installdir\" \"{name}\"\n}}\n"
            )
        };
        fs::write(
            steamapps.join("appmanifest_4000000.acf"),
            app_manifest(4000000, "Another Game"),
        )
        .unwrap();
        fs::write(
            steamapps.join("appmanifest_440.acf"),
            app_manifest(440, "Team Fortress 2"),
        )
        .unwrap();
        write_override(
            &fixture,
            r#"[{ "name": "Another Game", "slug": "another-game",
                  "ids": { "steam": 4000000, "proc": [] },
                  "save_locations": { "windows": ["{installDir}/Saves"], "linux": ["{installDir}/Saves"] },
                  "patterns": ["*.sav"], "notes": null }]"#,
        );

        let ctx = load(&fixture).unwrap();

        let added = ctx.game("another-game").unwrap();
        assert!(added.installed());
        assert_eq!(
            added.steam_app.unwrap().install_dir,
            steamapps.join("common/Another Game")
        );
        assert!(ctx.game("ds3").unwrap().steam_app.is_some());
        assert!(!ctx.steam().apps.contains_key(&440));
    }

    #[test]
    fn invalid_override_file_fails_with_its_path() {
        let fixture = Fixture::ds3();
        write_override(
            &fixture,
            r#"[{ "name": "x", "slug": "x", "ids": null,
                  "save_locations": { "windows": ["%AppData%/{steamid64}"], "linux": [] },
                  "patterns": ["*.sl2"], "notes": null }]"#,
        );

        let error = format!("{:#}", load(&fixture).unwrap_err());

        let path = fixture.dir.join("config").join("games.json");
        assert!(error.contains(path.as_str()), "{error}");
        assert!(error.contains("game 'x'"), "{error}");
        assert!(error.contains("unknown token {steamid64}"), "{error}");
    }
}
