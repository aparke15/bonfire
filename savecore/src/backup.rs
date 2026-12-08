use anyhow::Context as _;
use camino::Utf8Path;
use glob::Pattern;
use walkdir::WalkDir;

/// Prefix of the temporary files restore writes into a save directory.
pub(crate) const TEMP_PREFIX: &str = ".soft-souls-";

/// Paths (relative, `/`-separated, sorted) of the files under `dir` whose
/// name matches one of `patterns`. Restore's temporary files are skipped.
pub(crate) fn list_save_files(dir: &Utf8Path, patterns: &[String]) -> anyhow::Result<Vec<String>> {
    let patterns = compile_patterns(patterns);
    let mut files = Vec::new();
    for entry in WalkDir::new(dir).follow_links(false).sort_by_file_name() {
        let entry = entry.with_context(|| format!("failed to scan {dir}"))?;
        let name = entry.file_name().to_string_lossy();
        if !entry.file_type().is_file()
            || name.starts_with(TEMP_PREFIX)
            || !matches_any(&patterns, &name)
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

pub(crate) fn compile_patterns(patterns: &[String]) -> Vec<Pattern> {
    patterns
        .iter()
        .filter_map(|pattern| Pattern::new(pattern).ok())
        .collect()
}

pub(crate) fn matches_any(patterns: &[Pattern], file_name: &str) -> bool {
    patterns.iter().any(|pattern| pattern.matches(file_name))
}
