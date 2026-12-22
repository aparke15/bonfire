//! Which files in a save directory are save files: those whose name
//! matches one of the game's patterns (file-name globs). Restore's
//! temporary files ([`TEMP_PREFIX`]) never match, whatever the patterns.
//! Resolve, restore, watch and taking a snapshot all decide this here.

use anyhow::Context as _;
use camino::Utf8Path;
use glob::Pattern;
use walkdir::WalkDir;

/// Prefix of the temporary files restore writes into a save directory.
pub(crate) const TEMP_PREFIX: &str = ".soft-souls-";

/// Compiles the game's patterns; invalid ones are left out.
pub(crate) fn compile_patterns(patterns: &[String]) -> Vec<Pattern> {
    patterns
        .iter()
        .filter_map(|pattern| Pattern::new(pattern).ok())
        .collect()
}

/// Whether a file named `file_name` is a save file: it matches one of
/// `patterns` and isn't one of restore's temporary files.
pub(crate) fn matches_any(patterns: &[Pattern], file_name: &str) -> bool {
    !file_name.starts_with(TEMP_PREFIX) && patterns.iter().any(|pattern| pattern.matches(file_name))
}

/// Paths (relative, `/`-separated, sorted) of the save files under `dir`.
pub(crate) fn list_save_files(dir: &Utf8Path, patterns: &[String]) -> anyhow::Result<Vec<String>> {
    list_matching(dir, &compile_patterns(patterns))
}

/// [`list_save_files`] with patterns already compiled by
/// [`compile_patterns`], for callers that list the same directory often.
pub(crate) fn list_matching(dir: &Utf8Path, patterns: &[Pattern]) -> anyhow::Result<Vec<String>> {
    let mut files = Vec::new();
    for entry in WalkDir::new(dir).follow_links(false).sort_by_file_name() {
        let entry = entry.with_context(|| format!("failed to scan {dir}"))?;
        if !entry.file_type().is_file()
            || !matches_any(patterns, &entry.file_name().to_string_lossy())
        {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(dir)?
            .to_str()
            .context("save file path is not valid UTF-8")?
            .replace('\\', "/");
        files.push(relative);
    }
    Ok(files)
}

/// The patterns, in their given order, that at least one save file under
/// `dir` matches. Unreadable entries are skipped.
pub(crate) fn matching_patterns(dir: &Utf8Path, patterns: &[String]) -> Vec<String> {
    let compiled = patterns
        .iter()
        .filter_map(|pattern| Pattern::new(pattern).ok().map(|glob| (pattern, glob)))
        .collect::<Vec<_>>();
    let mut matched = vec![false; compiled.len()];
    for entry in WalkDir::new(dir).into_iter().filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy();
        if !entry.file_type().is_file() || name.starts_with(TEMP_PREFIX) {
            continue;
        }
        for (seen, (_, glob)) in matched.iter_mut().zip(&compiled) {
            *seen |= glob.matches(&name);
        }
    }
    compiled
        .into_iter()
        .zip(matched)
        .filter(|(_, seen)| *seen)
        .map(|((pattern, _), _)| pattern.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn restore_s_temporary_files_never_match() {
        let dir = crate::test_support::temp_dir();
        fs::write(dir.join("DS30000.sl2"), b"save").unwrap();
        fs::write(dir.join(format!("{TEMP_PREFIX}new-DS30000.sl2")), b"temp").unwrap();
        let patterns = vec!["*.sl2".to_string(), "*".to_string()];

        assert_eq!(list_save_files(&dir, &patterns).unwrap(), ["DS30000.sl2"]);
        let compiled = compile_patterns(&patterns);
        assert!(matches_any(&compiled, "DS30000.sl2"));
        assert!(!matches_any(
            &compiled,
            &format!("{TEMP_PREFIX}old-DS30000.sl2")
        ));

        // A directory holding only a leftover temporary file has no save.
        let leftover = crate::test_support::temp_dir();
        fs::write(
            leftover.join(format!("{TEMP_PREFIX}new-DS30000.sl2")),
            b"temp",
        )
        .unwrap();
        assert!(matching_patterns(&leftover, &patterns).is_empty());
        assert!(list_save_files(&leftover, &patterns).unwrap().is_empty());
        assert_eq!(matching_patterns(&dir, &patterns), patterns);
    }
}
