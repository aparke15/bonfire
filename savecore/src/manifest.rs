//! Built-in game manifests, the user's override file, and validation.
//!
//! The override file is a JSON array in the same format as the built-in
//! `assets/games.json`. An entry whose `slug` matches a built-in game
//! replaces it entirely; any other entry adds a game.

use crate::{GameManifest, resolve::KNOWN_TOKENS, resolve::SteamIdToken};
use anyhow::{Context as _, bail};
use camino::Utf8Path;
use glob::Pattern;
use std::{collections::HashSet, fs};

/// File name of the override file, looked for next to `config.toml`.
pub const OVERRIDE_FILE_NAME: &str = "games.json";

/// The manifests compiled into the binary.
pub fn built_in() -> anyhow::Result<Vec<GameManifest>> {
    serde_json::from_str(include_str!("../assets/games.json"))
        .context("the built-in game manifest is invalid")
}

/// Reads and validates the override file at `path`.
pub fn load_override(path: &Utf8Path) -> anyhow::Result<Vec<GameManifest>> {
    let text =
        fs::read_to_string(path).with_context(|| format!("failed to read game manifest {path}"))?;
    let manifests: Vec<GameManifest> = serde_json::from_str(&text)
        .with_context(|| format!("failed to parse game manifest {path}"))?;
    validate(&manifests).with_context(|| format!("invalid game manifest {path}"))?;
    Ok(manifests)
}

/// Replaces built-in games by slug and appends new ones, keeping the
/// built-in order.
pub fn merge(mut base: Vec<GameManifest>, overrides: Vec<GameManifest>) -> Vec<GameManifest> {
    for manifest in overrides {
        match base.iter_mut().find(|known| known.slug == manifest.slug) {
            Some(known) => *known = manifest,
            None => base.push(manifest),
        }
    }
    base
}

/// Checks every entry; the error names the first bad entry and why.
pub fn validate(manifests: &[GameManifest]) -> anyhow::Result<()> {
    let mut slugs = HashSet::new();
    for (index, manifest) in manifests.iter().enumerate() {
        let entry = if manifest.slug.is_empty() {
            format!("entry {}", index + 1)
        } else {
            format!("game '{}'", manifest.slug)
        };
        validate_one(manifest).with_context(|| entry.clone())?;
        if !slugs.insert(manifest.slug.as_str()) {
            bail!("{entry}: the slug is used more than once");
        }
    }
    Ok(())
}

fn validate_one(manifest: &GameManifest) -> anyhow::Result<()> {
    if manifest.slug.is_empty()
        || !manifest
            .slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        bail!(
            "slug '{}' must be non-empty and use only a-z, 0-9 and '-'",
            manifest.slug
        );
    }
    if manifest.name.trim().is_empty() {
        bail!("name is empty");
    }
    if manifest.patterns.is_empty() {
        bail!("patterns is empty; list the save file names to back up, e.g. \"*.sl2\"");
    }
    for pattern in &manifest.patterns {
        if pattern.trim().is_empty() || pattern.contains(['/', '\\']) {
            bail!("pattern '{pattern}' must be a non-empty file name glob, not a path");
        }
        Pattern::new(pattern)
            .with_context(|| format!("pattern '{pattern}' is not a valid glob"))?;
    }
    let locations = &manifest.save_locations;
    if locations.windows.is_empty() && locations.linux.is_empty() {
        bail!("save_locations has no windows or linux paths");
    }
    for template in locations.windows.iter().chain(&locations.linux) {
        validate_template(template).with_context(|| format!("save location '{template}'"))?;
    }
    Ok(())
}

fn validate_template(template: &str) -> anyhow::Result<()> {
    if template.trim().is_empty() {
        bail!("is empty");
    }
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            bail!("has an unclosed '{{'");
        };
        let token = &after[..end];
        if !KNOWN_TOKENS.contains(&token) {
            bail!(
                "uses unknown token {{{token}}}; known tokens: {}",
                KNOWN_TOKENS
                    .iter()
                    .map(|token| format!("{{{token}}}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        rest = &after[end + 1..];
    }
    let steam_tokens = SteamIdToken::ALL
        .iter()
        .filter(|token| template.contains(token.placeholder()))
        .count();
    if steam_tokens > 1 {
        bail!("uses more than one Steam account token");
    }
    if let Some(token) = SteamIdToken::find(template)
        && template.matches(token.placeholder()).count() > 1
    {
        bail!("uses {} more than once", token.placeholder());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{manifest, temp_dir};

    fn valid(slug: &str) -> GameManifest {
        let mut manifest = manifest(slug);
        manifest.save_locations.windows = vec!["%AppData%/Game/{steamId64}".into()];
        manifest.patterns = vec!["*.sl2".into()];
        manifest
    }

    fn error_of(manifests: &[GameManifest]) -> String {
        format!("{:#}", validate(manifests).unwrap_err())
    }

    #[test]
    fn built_in_manifests_are_valid() {
        validate(&built_in().unwrap()).unwrap();
    }

    #[test]
    fn rejects_duplicate_slugs() {
        assert!(error_of(&[valid("a"), valid("b"), valid("a")]).contains("game 'a'"));
        assert!(error_of(&[valid("a"), valid("a")]).contains("more than once"));
    }

    #[test]
    fn rejects_bad_entries_with_a_reason() {
        let mut no_patterns = valid("no-patterns");
        no_patterns.patterns.clear();
        assert!(error_of(&[no_patterns]).contains("game 'no-patterns': patterns is empty"));

        let mut bad_glob = valid("bad-glob");
        bad_glob.patterns = vec!["[*.sl2".into()];
        assert!(error_of(&[bad_glob]).contains("not a valid glob"));

        let mut path_glob = valid("path-glob");
        path_glob.patterns = vec!["saves/*.sl2".into()];
        assert!(error_of(&[path_glob]).contains("not a path"));

        let mut unknown_token = valid("token");
        unknown_token.save_locations.linux = vec!["{steamLib}/x/{steamId64}".into()];
        let error = error_of(&[unknown_token]);
        assert!(error.contains("unknown token {steamLib}"), "{error}");
        assert!(error.contains("{steamLibrary}"), "{error}");

        let mut two_ids = valid("two-ids");
        two_ids.save_locations.windows = vec!["%AppData%/{steamId64}/{steamAccountId}".into()];
        assert!(error_of(&[two_ids]).contains("more than one Steam account token"));

        let mut unclosed = valid("unclosed");
        unclosed.save_locations.windows = vec!["%AppData%/{steamId64".into()];
        assert!(error_of(&[unclosed]).contains("unclosed"));

        let mut no_locations = valid("nowhere");
        no_locations.save_locations.windows.clear();
        assert!(error_of(&[no_locations]).contains("no windows or linux paths"));

        let mut bad_slug = valid("Bad Slug");
        bad_slug.name = "x".into();
        assert!(error_of(&[bad_slug]).contains("slug 'Bad Slug'"));

        let mut empty_slug = valid("");
        empty_slug.name = "x".into();
        assert!(error_of(&[valid("ok"), empty_slug]).contains("entry 2"));
    }

    #[test]
    fn merge_replaces_by_slug_and_appends_new_games() {
        let mut replaced = valid("b");
        replaced.name = "B, but mine".into();
        let merged = merge(vec![valid("a"), valid("b")], vec![valid("c"), replaced]);

        let slugs = merged.iter().map(|m| m.slug.as_str()).collect::<Vec<_>>();
        assert_eq!(slugs, ["a", "b", "c"]);
        assert_eq!(merged[1].name, "B, but mine");
    }

    #[test]
    fn load_override_names_the_file_in_errors() {
        let dir = temp_dir();
        let path = dir.join(OVERRIDE_FILE_NAME);

        fs::write(&path, "{ not json").unwrap();
        let error = format!("{:#}", load_override(&path).unwrap_err());
        assert!(error.contains("failed to parse game manifest"), "{error}");
        assert!(error.contains(path.as_str()), "{error}");

        fs::write(
            &path,
            serde_json::to_string(&[valid("a"), valid("a")]).unwrap(),
        )
        .unwrap();
        let error = format!("{:#}", load_override(&path).unwrap_err());
        assert!(error.contains("invalid game manifest"), "{error}");
        assert!(error.contains("more than once"), "{error}");

        fs::write(&path, serde_json::to_string(&[valid("a")]).unwrap()).unwrap();
        assert_eq!(load_override(&path).unwrap()[0].slug, "a");
    }
}
