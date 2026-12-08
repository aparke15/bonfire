//! Sidecar files: small versioned JSON files the store keeps next to
//! snapshots, such as a game's `quick.json` and `folders.json` or a trashed
//! snapshot's `trashed.json`.
//!
//! Every sidecar is written atomically (to a `.partial` file, then renamed
//! into place) and carries a `format_version`, which reading checks.

use anyhow::{Context as _, bail};
use camino::Utf8Path;
use serde::{Serialize, de::DeserializeOwned};
use std::{fs, io};

/// A sidecar's schema: the file it lives in and its format version. The
/// file holds the type's fields plus `format_version`.
pub(crate) trait Sidecar: Serialize + DeserializeOwned {
    const FILE_NAME: &'static str;
    const FORMAT_VERSION: u32;
}

/// Reads the sidecar at `path`; `None` if there is no file.
pub(crate) fn read<S: Sidecar>(path: &Utf8Path) -> anyhow::Result<Option<S>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("failed to read {path}")),
    };
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).with_context(|| format!("{path} is unreadable"))?;
    if value
        .get("format_version")
        .and_then(serde_json::Value::as_u64)
        != Some(u64::from(S::FORMAT_VERSION))
    {
        bail!("{path} was written by an incompatible version");
    }
    serde_json::from_value(value)
        .map(Some)
        .with_context(|| format!("{path} is unreadable"))
}

/// Writes the sidecar at `path` atomically.
pub(crate) fn write<S: Sidecar>(path: &Utf8Path, sidecar: &S) -> anyhow::Result<()> {
    let mut value = serde_json::to_value(sidecar)?;
    let Some(fields) = value.as_object_mut() else {
        bail!("{} must serialize as a JSON object", S::FILE_NAME);
    };
    fields.insert("format_version".into(), S::FORMAT_VERSION.into());
    write_json(path, &value)
}

/// Writes `value` as pretty JSON to `path` atomically: to a `.partial` file
/// next to it, then renamed into place.
pub(crate) fn write_json(path: &Utf8Path, value: &impl Serialize) -> anyhow::Result<()> {
    let partial = path.with_file_name(format!("{}.partial", path.file_name().unwrap_or("sidecar")));
    fs::write(&partial, serde_json::to_vec_pretty(value)?)
        .with_context(|| format!("failed to write {partial}"))?;
    fs::rename(&partial, path).with_context(|| format!("failed to move {partial} into place"))
}

/// Removes the sidecar at `path`, if there is one.
pub(crate) fn remove(path: &Utf8Path) -> anyhow::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("failed to remove {path}"))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Example {
        names: Vec<String>,
    }

    impl Sidecar for Example {
        const FILE_NAME: &'static str = "example.json";
        const FORMAT_VERSION: u32 = 2;
    }

    #[test]
    fn sidecars_round_trip_with_their_version() {
        let dir = crate::test_support::temp_dir();
        let path = dir.join(Example::FILE_NAME);
        assert_eq!(read::<Example>(&path).unwrap(), None);

        let example = Example {
            names: vec!["Bosses".into()],
        };
        write(&path, &example).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["format_version"], 2);
        assert_eq!(read::<Example>(&path).unwrap(), Some(example));
        assert!(!dir.join("example.json.partial").exists());

        remove(&path).unwrap();
        remove(&path).unwrap();
        assert_eq!(read::<Example>(&path).unwrap(), None);
    }

    #[test]
    fn other_versions_and_garbage_are_errors_naming_the_file() {
        let dir = crate::test_support::temp_dir();
        let path = dir.join(Example::FILE_NAME);
        fs::write(&path, br#"{"format_version":1,"names":[]}"#).unwrap();
        let error = read::<Example>(&path).unwrap_err().to_string();
        assert!(error.contains("incompatible version") && error.contains("example.json"));

        fs::write(&path, b"{").unwrap();
        let error = read::<Example>(&path).unwrap_err().to_string();
        assert!(error.contains("unreadable") && error.contains("example.json"));
    }
}
