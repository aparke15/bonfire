//! Save path templates and candidate selection.
//!
//! Template tokens:
//!
//! - `{steamLibrary}`: the `steamapps` directory of the library the game is
//!   installed in (Proton prefixes live in `{steamLibrary}/compatdata`).
//! - `{installDir}`: the game's install directory.
//! - One Steam account token, in the spelling the game uses for its
//!   per-account folder: `{steamId64}` (17-digit decimal SteamID64),
//!   `{steamId64Hex}` (the SteamID64 as 16 hex digits, e.g. Dark Souls II and
//!   III) or `{steamAccountId}` (the 32-bit account ID, e.g. Dark Souls
//!   Remastered). Without an explicit Steam ID the folders that exist are
//!   found by name; with one, it is converted to the template's spelling.
//!   Candidates always report the account as a decimal SteamID64.
//! - On Windows, `%VAR%` environment variables (plus `%Documents%`), and `~`
//!   everywhere.
//!
//! Templates use `/`. Resolved paths use the platform's separators, with
//! doubled separators collapsed (see [`native_separators`]).

use crate::{GameManifest, steam::SteamApp, types::ResolvedSaveCandidate};
use anyhow::bail;
use camino::Utf8PathBuf;
use glob::Pattern;
use std::{collections::HashMap, fs};
use walkdir::WalkDir;

const STEAM_LIBRARY_TOKEN: &str = "{steamLibrary}";
const INSTALL_DIR_TOKEN: &str = "{installDir}";

/// SteamID64 of the individual account with account ID 0 in the public
/// universe; account IDs are offsets from it.
const STEAM_ID64_BASE: u64 = 76_561_197_960_265_728;

/// Every `{token}` a save location may contain.
pub const KNOWN_TOKENS: [&str; 5] = [
    "steamLibrary",
    "installDir",
    "steamId64",
    "steamId64Hex",
    "steamAccountId",
];

/// How a save path spells the Steam account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SteamIdToken {
    /// `{steamId64}`: 17 decimal digits.
    Decimal,
    /// `{steamId64Hex}`: 16 hex digits.
    Hex,
    /// `{steamAccountId}`: the low 32 bits, in decimal.
    AccountId,
}

impl SteamIdToken {
    pub(crate) const ALL: [Self; 3] = [Self::Decimal, Self::Hex, Self::AccountId];

    pub(crate) fn placeholder(self) -> &'static str {
        match self {
            Self::Decimal => "{steamId64}",
            Self::Hex => "{steamId64Hex}",
            Self::AccountId => "{steamAccountId}",
        }
    }

    fn name(self) -> &'static str {
        let placeholder = self.placeholder();
        &placeholder[1..placeholder.len() - 1]
    }

    /// The SteamID64 a directory name stands for, if it is spelled this way.
    fn parse_dir_name(self, name: &str) -> Option<u64> {
        match self {
            Self::Decimal => is_steam_id64_dir_name(name)
                .then(|| name.parse().ok())
                .flatten(),
            Self::Hex => (name.len() == 16 && name.chars().all(|c| c.is_ascii_hexdigit()))
                .then(|| u64::from_str_radix(name, 16).ok())
                .flatten(),
            Self::AccountId => {
                (!name.is_empty() && name.len() <= 10 && name.chars().all(|c| c.is_ascii_digit()))
                    .then(|| name.parse::<u32>().ok())
                    .flatten()
                    .map(|account| STEAM_ID64_BASE + u64::from(account))
            }
        }
    }

    fn format(self, steam_id64: u64) -> String {
        match self {
            Self::Decimal => steam_id64.to_string(),
            Self::Hex => format!("{steam_id64:016x}"),
            Self::AccountId => (steam_id64 & 0xFFFF_FFFF).to_string(),
        }
    }

    /// The account token in `template`, if any.
    pub(crate) fn find(template: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|token| template.contains(token.placeholder()))
    }
}

/// One Steam account a template resolves for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SteamAccountDir {
    token: SteamIdToken,
    /// The folder name as it appears in the path.
    dir_name: String,
    steam_id64: u64,
}

fn expand_for_platform(
    template: &str,
    vars: &HashMap<&str, String>,
    platform: &str,
    env_vars: &HashMap<String, String>,
) -> Utf8PathBuf {
    let mut s = template.to_string();

    for (k, v) in vars {
        s = s.replace(&format!("{{{}}}", k), v);
    }

    if platform == "windows" {
        s = expand_windows_env_vars(&s, env_vars);
    }

    // `~` only: `$VAR` expansion would turn a literal `$` in a path into an
    // error, and Windows `%VAR%` is handled above.
    Utf8PathBuf::from(shellexpand::tilde(&s).to_string())
}

pub fn resolve_save_candidates(
    manifest: &GameManifest,
    steam_app: Option<&SteamApp>,
    steam_id64: Option<&str>,
) -> anyhow::Result<Vec<ResolvedSaveCandidate>> {
    resolve_save_candidates_for_platform(
        manifest,
        steam_app,
        steam_id64,
        current_platform(),
        &platform_env_vars(),
    )
}

fn resolve_save_candidates_for_platform(
    manifest: &GameManifest,
    steam_app: Option<&SteamApp>,
    steam_id64: Option<&str>,
    platform: &str,
    env_vars: &HashMap<String, String>,
) -> anyhow::Result<Vec<ResolvedSaveCandidate>> {
    let steam_id64 = steam_id64.map(parse_steam_id64).transpose()?;
    let templates = platform_save_locations_for(manifest, platform);
    let mut candidates = Vec::new();

    for template in templates {
        let Some(template) = template_with_steam_app(template, steam_app) else {
            continue;
        };
        let expanded_template = expand_for_platform(&template, &HashMap::new(), platform, env_vars);
        let accounts = steam_accounts_for_template(expanded_template.as_str(), steam_id64)?;

        if accounts.is_empty() {
            candidates.push(candidate_from_template_for_platform(
                manifest, &template, None, platform, env_vars,
            ));
        } else {
            for account in &accounts {
                candidates.push(candidate_from_template_for_platform(
                    manifest,
                    &template,
                    Some(account),
                    platform,
                    env_vars,
                ));
            }
        }
    }

    candidates.sort_by(|left, right| left.path.cmp(&right.path));
    candidates.dedup_by(|left, right| left.path == right.path);

    Ok(candidates)
}

/// Parses an explicit SteamID64 (decimal, as Steam shows it).
pub fn parse_steam_id64(value: &str) -> anyhow::Result<u64> {
    let value = value.trim();
    match value.parse::<u64>() {
        Ok(id) if is_steam_id64_dir_name(value) => Ok(id),
        _ => bail!("'{value}' is not a SteamID64 (a 17-digit number such as 76561198000000000)"),
    }
}

/// Fills in `{steamLibrary}` and `{installDir}`; `None` when the template
/// needs them and the game isn't installed.
fn template_with_steam_app(template: &str, steam_app: Option<&SteamApp>) -> Option<String> {
    if !template.contains(STEAM_LIBRARY_TOKEN) && !template.contains(INSTALL_DIR_TOKEN) {
        return Some(template.to_string());
    }

    let steam_app = steam_app?;
    Some(
        template
            .replace(STEAM_LIBRARY_TOKEN, steam_app.steamapps_dir.as_str())
            .replace(INSTALL_DIR_TOKEN, steam_app.install_dir.as_str()),
    )
}

pub fn select_best_candidate(
    candidates: &[ResolvedSaveCandidate],
) -> Option<&ResolvedSaveCandidate> {
    candidates
        .iter()
        .filter(|candidate| candidate.exists)
        .max_by_key(|candidate| {
            (
                !candidate.matched_patterns.is_empty(),
                candidate.matched_patterns.len(),
            )
        })
}

fn platform_save_locations_for<'a>(manifest: &'a GameManifest, platform: &str) -> &'a [String] {
    match platform {
        "windows" => &manifest.save_locations.windows,
        _ => &manifest.save_locations.linux,
    }
}

fn steam_accounts_for_template(
    template: &str,
    steam_id64: Option<u64>,
) -> anyhow::Result<Vec<SteamAccountDir>> {
    let Some(token) = SteamIdToken::find(template) else {
        return Ok(Vec::new());
    };
    let existing = infer_steam_account_dirs(template, token)?;

    let Some(steam_id64) = steam_id64 else {
        return Ok(existing);
    };
    // Prefer the folder as it is spelled on disk (hex case can differ).
    let account = existing
        .into_iter()
        .find(|account| account.steam_id64 == steam_id64)
        .unwrap_or_else(|| SteamAccountDir {
            token,
            dir_name: token.format(steam_id64),
            steam_id64,
        });
    Ok(vec![account])
}

fn candidate_from_template_for_platform(
    manifest: &GameManifest,
    template: &str,
    account: Option<&SteamAccountDir>,
    platform: &str,
    env_vars: &HashMap<String, String>,
) -> ResolvedSaveCandidate {
    let vars = account
        .map(|account| HashMap::from([(account.token.name(), account.dir_name.clone())]))
        .unwrap_or_default();
    let path = Utf8PathBuf::from(native_separators(
        expand_for_platform(template, &vars, platform, env_vars).as_str(),
        cfg!(windows),
    ));
    let exists = path.is_dir();
    let matched_patterns = if exists {
        matching_patterns(&path, &manifest.patterns)
    } else {
        Vec::new()
    };

    ResolvedSaveCandidate {
        path: path.to_string(),
        source_template: template.to_string(),
        steam_id64: account.map(|account| account.steam_id64.to_string()),
        exists,
        matched_patterns,
    }
}

fn platform_env_vars() -> HashMap<String, String> {
    let mut vars: HashMap<String, String> = std::env::vars().collect();
    // `%Documents%` is not a real variable. Ask the OS for the folder (the
    // Known Folder on Windows), which follows OneDrive and other
    // redirection; `%USERPROFILE%/Documents` is only the fallback.
    if let Some(documents) = directories::UserDirs::new().and_then(|dirs| {
        dirs.document_dir()
            .and_then(|dir| dir.to_str())
            .map(str::to_owned)
    }) {
        vars.entry("Documents".into()).or_insert(documents);
    }
    vars
}

fn expand_windows_env_vars(template: &str, env_vars: &HashMap<String, String>) -> String {
    let mut output = String::new();
    let mut remainder = template;

    while let Some(start) = remainder.find('%') {
        output.push_str(&remainder[..start]);
        let after_start = &remainder[start + 1..];
        let Some(end) = after_start.find('%') else {
            output.push_str(&remainder[start..]);
            return output;
        };

        let name = &after_start[..end];
        if let Some(value) = windows_env_value(name, env_vars) {
            output.push_str(&value);
        } else {
            output.push('%');
            output.push_str(name);
            output.push('%');
        }
        remainder = &after_start[end + 1..];
    }

    output.push_str(remainder);
    output
}

fn windows_env_value(name: &str, env_vars: &HashMap<String, String>) -> Option<String> {
    let value = env_vars
        .iter()
        .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then(|| value.clone()));

    if value.is_some() {
        return value;
    }

    if name.eq_ignore_ascii_case("documents") {
        return env_vars
            .iter()
            .find_map(|(key, value)| {
                key.eq_ignore_ascii_case("USERPROFILE")
                    .then(|| value.clone())
            })
            .map(|profile| format!("{profile}/Documents"));
    }

    None
}

/// Finds the per-account folders that exist for `template`, in the
/// spelling `token` stands for.
fn infer_steam_account_dirs(
    template: &str,
    token: SteamIdToken,
) -> anyhow::Result<Vec<SteamAccountDir>> {
    let Some((prefix, suffix)) = template.split_once(token.placeholder()) else {
        bail!("template does not contain {}", token.placeholder());
    };
    let parent = Utf8PathBuf::from(shellexpand::tilde(prefix.trim_end_matches('/')).to_string());

    if !parent.is_dir() {
        return Ok(Vec::new());
    }

    let mut accounts = Vec::new();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(steam_id64) = token.parse_dir_name(&name) else {
            continue;
        };
        if suffix.is_empty() || entry.path().join(suffix.trim_start_matches('/')).exists() {
            accounts.push(SteamAccountDir {
                token,
                dir_name: name,
                steam_id64,
            });
        }
    }

    accounts.sort_by(|left, right| left.dir_name.cmp(&right.dir_name));
    Ok(accounts)
}

fn matching_patterns(path: &Utf8PathBuf, patterns: &[String]) -> Vec<String> {
    let compiled = patterns
        .iter()
        .filter_map(|pattern| Pattern::new(pattern).ok().map(|glob| (pattern, glob)))
        .collect::<Vec<_>>();
    let mut matches = Vec::new();

    for entry in WalkDir::new(path).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }

        let file_name = entry.file_name().to_string_lossy();
        for (pattern, glob) in &compiled {
            let pattern = pattern.as_str();
            if glob.matches(&file_name) && !matches.iter().any(|matched| matched == pattern) {
                matches.push(pattern.to_string());
            }
        }
    }

    matches
}

/// Writes `path` the way the platform does: on Windows (`windows`) with
/// backslashes only, since templates join with `/` and Windows paths mix
/// in `\`; elsewhere with `/`. Doubled separators collapse, except a
/// leading pair (a Windows network path).
pub(crate) fn native_separators(path: &str, windows: bool) -> String {
    let separator = if windows { '\\' } else { '/' };
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        let c = if windows && c == '/' { '\\' } else { c };
        if c == separator && out.ends_with(separator) && out.len() > 1 {
            continue;
        }
        out.push(c);
    }
    out
}

pub fn is_steam_id64_dir_name(name: &str) -> bool {
    name.len() == 17 && name.chars().all(|c| c.is_ascii_digit())
}

pub fn current_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8Path;
    use std::{fs, time::SystemTime};

    #[test]
    fn expands_tilde_and_template_vars() {
        let path = expand_for_platform(
            "~/AppData/{steamId64}",
            &HashMap::from([("steamId64", "76561198000000000".to_string())]),
            "linux",
            &HashMap::new(),
        );

        assert!(path.as_str().contains("76561198000000000"));
        assert!(!path.as_str().contains('{'));
    }

    #[test]
    fn expands_windows_known_env_vars_case_insensitively() {
        let env = HashMap::from([
            (
                "APPDATA".to_string(),
                "/home/test/AppData/Roaming".to_string(),
            ),
            (
                "LOCALAPPDATA".to_string(),
                "/home/test/AppData/Local".to_string(),
            ),
            ("USERPROFILE".to_string(), "/home/test".to_string()),
        ]);

        let path = expand_for_platform(
            "%AppData%/DarkSoulsIII/{steamId64}",
            &HashMap::from([("steamId64", "76561198000000000".to_string())]),
            "windows",
            &env,
        );

        assert_eq!(
            path.as_str(),
            "/home/test/AppData/Roaming/DarkSoulsIII/76561198000000000"
        );
        assert_eq!(
            expand_windows_env_vars("%Documents%/Game", &env),
            "/home/test/Documents/Game"
        );
    }

    #[test]
    fn windows_paths_use_backslashes_only() {
        assert_eq!(
            native_separators(r"G://SteamLibrary\steamapps/common\Lies of P/LiesofP", true),
            r"G:\SteamLibrary\steamapps\common\Lies of P\LiesofP"
        );
        assert_eq!(
            native_separators(r"C:\Users\x/AppData/Roaming/DarkSoulsIII", true),
            r"C:\Users\x\AppData\Roaming\DarkSoulsIII"
        );
        assert_eq!(
            native_separators(r"C:\Users\x\\Documents//\NBGI\", true),
            r"C:\Users\x\Documents\NBGI\"
        );
        // A network path keeps its leading pair.
        assert_eq!(
            native_separators(r"\\server\share/saves", true),
            r"\\server\share\saves"
        );
        assert_eq!(
            native_separators(r"//server/share\\saves", true),
            r"\\server\share\saves"
        );
    }

    #[test]
    fn unix_paths_collapse_doubled_slashes_and_keep_backslashes() {
        assert_eq!(
            native_separators("/home/x//.steam/steam///steamapps/", false),
            "/home/x/.steam/steam/steamapps/"
        );
        // A backslash is an ordinary file name character on Unix.
        assert_eq!(native_separators(r"/saves/a\b", false), r"/saves/a\b");
    }

    #[test]
    fn resolved_paths_use_native_separators() {
        let dir = crate::test_support::temp_dir();
        let env = HashMap::from([("APPDATA".to_string(), format!("{}/", dir.as_str()))]);
        let manifest = account_manifest("%AppData%//Game/saves", &["*.sav"]);
        let candidates =
            resolve_save_candidates_for_platform(&manifest, None, None, "windows", &env).unwrap();
        let expected = native_separators(&format!("{}/Game/saves", dir.as_str()), cfg!(windows));
        assert_eq!(candidates[0].path, expected);
        let foreign = if cfg!(windows) { '/' } else { '\\' };
        assert!(
            !candidates[0].path.contains(foreign),
            "{}",
            candidates[0].path
        );
    }

    #[test]
    fn recognizes_only_17_digit_steam_ids() {
        assert!(is_steam_id64_dir_name("76561198000000000"));
        assert!(!is_steam_id64_dir_name("7656119800000000"));
        assert!(!is_steam_id64_dir_name("7656119800000000a"));
    }

    #[test]
    fn infers_steam_id_dirs_from_template_parent() {
        let root = unique_temp_dir("steam-id-infer");
        fs::create_dir_all(root.join("76561198000000000")).unwrap();
        fs::create_dir_all(root.join("not-a-steam-id")).unwrap();

        let template = format!("{}/{{steamId64}}", root);
        let ids = infer_steam_account_dirs(&template, SteamIdToken::Decimal).unwrap();

        assert_eq!(
            ids,
            vec![SteamAccountDir {
                token: SteamIdToken::Decimal,
                dir_name: "76561198000000000".into(),
                steam_id64: 76561198000000000,
            }]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn converts_steam_ids_between_spellings() {
        let id = 76561198000000000;
        assert_eq!(SteamIdToken::Decimal.format(id), "76561198000000000");
        assert_eq!(SteamIdToken::Hex.format(id), "01100001025e4c00");
        assert_eq!(SteamIdToken::AccountId.format(id), "39734272");

        for token in SteamIdToken::ALL {
            assert_eq!(token.parse_dir_name(&token.format(id)), Some(id));
        }
        assert_eq!(
            SteamIdToken::Hex.parse_dir_name("01100001025E4C00"),
            Some(id)
        );
        assert_eq!(SteamIdToken::Hex.parse_dir_name("76561198000000000"), None);
        assert_eq!(SteamIdToken::Hex.parse_dir_name("01100001025e4c0g"), None);
        assert_eq!(
            SteamIdToken::AccountId.parse_dir_name("76561198000000000"),
            None
        );
        assert_eq!(SteamIdToken::AccountId.parse_dir_name("9999999999"), None);
        assert_eq!(SteamIdToken::AccountId.parse_dir_name(""), None);
    }

    #[test]
    fn rejects_malformed_explicit_steam_ids() {
        assert_eq!(
            parse_steam_id64(" 76561198000000000 ").unwrap(),
            76561198000000000
        );
        for bad in ["", "39734272", "01100001025e4c00", "7656119800000000x"] {
            let err = parse_steam_id64(bad).unwrap_err();
            assert!(format!("{err}").contains("not a SteamID64"), "{bad}");
        }
    }

    fn account_manifest(windows: &str, patterns: &[&str]) -> GameManifest {
        let mut manifest = crate::test_support::manifest("game");
        manifest.save_locations.windows = vec![windows.to_string()];
        manifest.patterns = patterns.iter().map(ToString::to_string).collect();
        manifest
    }

    #[test]
    fn resolves_hex_and_account_id_folders_as_steam_id64() {
        let dir = crate::test_support::temp_dir();
        let env = HashMap::from([("APPDATA".to_string(), dir.to_string())]);
        fs::create_dir_all(dir.join("DarkSoulsIII/01100001025e4c00")).unwrap();
        fs::write(dir.join("DarkSoulsIII/01100001025e4c00/DS30000.sl2"), b"x").unwrap();
        // A decimal-looking folder isn't a hex account folder.
        fs::create_dir_all(dir.join("DarkSoulsIII/76561198000000000")).unwrap();
        fs::create_dir_all(dir.join("NBGI/39734272")).unwrap();
        fs::create_dir_all(dir.join("NBGI/76561198000000000")).unwrap();

        let hex = account_manifest("%AppData%/DarkSoulsIII/{steamId64Hex}", &["DS3*.sl2"]);
        let candidates =
            resolve_save_candidates_for_platform(&hex, None, None, "windows", &env).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            Utf8Path::new(&candidates[0].path),
            dir.join("DarkSoulsIII/01100001025e4c00")
        );
        assert_eq!(
            candidates[0].steam_id64.as_deref(),
            Some("76561198000000000")
        );
        assert_eq!(candidates[0].matched_patterns, vec!["DS3*.sl2"]);

        let account = account_manifest("%AppData%/NBGI/{steamAccountId}", &["DRAKS*.sl2"]);
        let candidates =
            resolve_save_candidates_for_platform(&account, None, None, "windows", &env).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            Utf8Path::new(&candidates[0].path),
            dir.join("NBGI/39734272")
        );
        assert_eq!(
            candidates[0].steam_id64.as_deref(),
            Some("76561198000000000")
        );
    }

    #[test]
    fn explicit_steam_id_is_converted_to_the_template_spelling() {
        let dir = crate::test_support::temp_dir();
        let env = HashMap::from([("APPDATA".to_string(), dir.to_string())]);
        // Upper-case on disk: the existing folder wins over the formatted name.
        fs::create_dir_all(dir.join("DarkSoulsII/01100001025E4C00")).unwrap();

        let hex = account_manifest("%AppData%/DarkSoulsII/{steamId64Hex}", &["*.sl2"]);
        let candidates = resolve_save_candidates_for_platform(
            &hex,
            None,
            Some("76561198000000000"),
            "windows",
            &env,
        )
        .unwrap();
        assert_eq!(
            Utf8Path::new(&candidates[0].path),
            dir.join("DarkSoulsII/01100001025E4C00")
        );
        assert!(candidates[0].exists);

        let account = account_manifest("%AppData%/NBGI/{steamAccountId}", &["*.sl2"]);
        let candidates = resolve_save_candidates_for_platform(
            &account,
            None,
            Some("76561198000000001"),
            "windows",
            &env,
        )
        .unwrap();
        assert_eq!(
            Utf8Path::new(&candidates[0].path),
            dir.join("NBGI/39734273")
        );
        assert!(!candidates[0].exists);
        assert_eq!(
            candidates[0].steam_id64.as_deref(),
            Some("76561198000000001")
        );

        let err =
            resolve_save_candidates_for_platform(&account, None, Some("39734273"), "windows", &env)
                .unwrap_err();
        assert!(format!("{err}").contains("not a SteamID64"));
    }

    #[test]
    fn install_dir_token_needs_an_installed_game() {
        let dir = crate::test_support::temp_dir();
        let install_dir = dir.join("steamapps/common/Lies of P");
        let save_dir = install_dir.join("LiesofP/Saved/SaveGames/39734272");
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(save_dir.join("SaveData-1_Character_1.sav"), b"x").unwrap();
        let manifest = account_manifest(
            "{installDir}/LiesofP/Saved/SaveGames/{steamAccountId}",
            &["*.sav"],
        );
        let app = SteamApp {
            appid: 1627720,
            name: "Lies of P".into(),
            steamapps_dir: dir.join("steamapps"),
            install_dir,
        };

        let candidates = resolve_save_candidates_for_platform(
            &manifest,
            Some(&app),
            None,
            "windows",
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(Utf8Path::new(&candidates[0].path), save_dir);
        assert_eq!(candidates[0].matched_patterns, vec!["*.sav"]);

        let candidates =
            resolve_save_candidates_for_platform(&manifest, None, None, "windows", &HashMap::new())
                .unwrap();
        assert!(candidates.is_empty());
    }

    #[test]
    fn resolves_proton_save_from_detected_steam_library() {
        let steamapps = unique_temp_dir("steam-library-token").join("steamapps");
        let save_dir = steamapps.join("compatdata/374320/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsIII/76561198000000000");
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(save_dir.join("DS30000.sl2"), b"fake save").unwrap();
        let manifest = GameManifest {
            name: "dark souls iii".to_string(),
            slug: "ds3".to_string(),
            ids: None,
            save_locations: crate::SaveLocations {
                windows: Vec::new(),
                linux: vec!["{steamLibrary}/compatdata/374320/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsIII/{steamId64}".to_string()],
            },
            patterns: vec!["DS*.sl2".to_string()],
            notes: None,
        };
        let app = SteamApp {
            appid: 374320,
            name: "DARK SOULS III".to_string(),
            steamapps_dir: steamapps.clone(),
            install_dir: steamapps.join("common/DARK SOULS III"),
        };

        let candidates = resolve_save_candidates_for_platform(
            &manifest,
            Some(&app),
            None,
            "linux",
            &HashMap::new(),
        )
        .unwrap();

        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].steam_id64.as_deref(),
            Some("76561198000000000")
        );
        assert_eq!(candidates[0].matched_patterns, vec!["DS*.sl2"]);

        fs::remove_dir_all(steamapps.parent().unwrap()).unwrap();
    }

    /// Where each built-in game keeps a save for [`test_support::STEAM_ID`]
    /// (account ID 39734272, hex 01100001025e4c00): Windows path relative to
    /// the user profile, path inside the Proton prefix's user folder, and a
    /// save file name.
    const BUILT_IN_SAVES: [(&str, &str, &str); 9] = [
        (
            "ds1r",
            "Documents/NBGI/DARK SOULS REMASTERED/39734272",
            "DRAKS0005.sl2",
        ),
        (
            "ds2",
            "AppData/Roaming/DarkSoulsII/01100001025e4c00",
            "DARKSII0000.sl2",
        ),
        (
            "ds2-sotfs",
            "AppData/Roaming/DarkSoulsII/01100001025e4c00",
            "DS2SOFS0000.sl2",
        ),
        (
            "ds3",
            "AppData/Roaming/DarkSoulsIII/01100001025e4c00",
            "DS30000.sl2",
        ),
        (
            "sekiro",
            "AppData/Roaming/Sekiro/76561198000000000",
            "S0000.sl2",
        ),
        (
            "elden-ring",
            "AppData/Roaming/EldenRing/76561198000000000",
            "ER0000.co2",
        ),
        (
            "ac6",
            "AppData/Roaming/ArmoredCore6/76561198000000000",
            "AC60000.sl2.bak",
        ),
        (
            "nightreign",
            "AppData/Roaming/Nightreign/76561198000000000",
            "NR0000.sl2",
        ),
        // Saved in the install folder, on both platforms.
        ("lies-of-p", "", "SaveData-1_Character_1.sav"),
    ];

    fn built_in_save_dir(slug: &str, user_dir: &Utf8PathBuf, app: &SteamApp) -> Utf8PathBuf {
        let (_, relative, _) = BUILT_IN_SAVES
            .iter()
            .find(|(game, _, _)| *game == slug)
            .unwrap();
        if relative.is_empty() {
            app.install_dir.join("LiesofP/Saved/SaveGames/39734272")
        } else {
            user_dir.join(relative)
        }
    }

    fn fake_app(dir: &camino::Utf8Path, appid: u32) -> SteamApp {
        SteamApp {
            appid,
            name: appid.to_string(),
            steamapps_dir: dir.join("library/steamapps"),
            install_dir: dir.join(format!("library/steamapps/common/{appid}")),
        }
    }

    #[test]
    fn every_built_in_game_resolves_on_windows_and_proton() {
        let manifests = crate::load_manifests().unwrap();
        assert_eq!(manifests.len(), BUILT_IN_SAVES.len());

        for manifest in &manifests {
            let appid = manifest.steam_appid().unwrap();
            let (_, _, file) = BUILT_IN_SAVES
                .iter()
                .find(|(game, _, _)| *game == manifest.slug)
                .unwrap_or_else(|| panic!("no fixture for {}", manifest.slug));

            for platform in ["windows", "linux"] {
                let dir = crate::test_support::temp_dir();
                let app = fake_app(&dir, appid);
                let user_dir = match platform {
                    "windows" => dir.join("Users/test"),
                    _ => app
                        .steamapps_dir
                        .join(format!("compatdata/{appid}/pfx/drive_c/users/steamuser")),
                };
                let save_dir = built_in_save_dir(&manifest.slug, &user_dir, &app);
                fs::create_dir_all(&save_dir).unwrap();
                fs::write(save_dir.join(file), b"save").unwrap();
                fs::write(save_dir.join("steam_autocloud.vdf"), b"").unwrap();
                let env = HashMap::from([
                    (
                        "APPDATA".to_string(),
                        user_dir.join("AppData/Roaming").to_string(),
                    ),
                    (
                        "LOCALAPPDATA".to_string(),
                        user_dir.join("AppData/Local").to_string(),
                    ),
                    ("USERPROFILE".to_string(), user_dir.to_string()),
                ]);

                let candidates = resolve_save_candidates_for_platform(
                    manifest,
                    Some(&app),
                    None,
                    platform,
                    &env,
                )
                .unwrap();

                let context = format!("{} on {platform}: {candidates:?}", manifest.slug);
                let best = select_best_candidate(&candidates).expect(&context);
                assert_eq!(Utf8Path::new(&best.path), save_dir, "{context}");
                assert_eq!(
                    best.steam_id64.as_deref(),
                    Some(crate::test_support::STEAM_ID),
                    "{context}"
                );
                assert_eq!(best.matched_patterns.len(), 1, "{context}");
            }
        }
    }

    #[test]
    fn selects_existing_candidate_with_pattern_match() {
        let candidates = vec![
            ResolvedSaveCandidate {
                path: "/tmp/nomatch".to_string(),
                source_template: "a".to_string(),
                steam_id64: None,
                exists: true,
                matched_patterns: Vec::new(),
            },
            ResolvedSaveCandidate {
                path: "/tmp/match".to_string(),
                source_template: "b".to_string(),
                steam_id64: None,
                exists: true,
                matched_patterns: vec!["*.sl2".to_string()],
            },
        ];

        assert_eq!(
            select_best_candidate(&candidates).unwrap().path,
            "/tmp/match"
        );
    }

    fn unique_temp_dir(name: &str) -> Utf8PathBuf {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Utf8PathBuf::from_path_buf(std::env::temp_dir().join(format!("savecore-{name}-{nanos}")))
            .unwrap()
    }
}
