//! Native recent-access metadata. Document bytes and revisions are independent.

use crate::json;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path};
use uuid::{Uuid, Version};

pub(crate) const FILE_NAME: &str = "recent-access.json";
pub(crate) const MAX_BYTES: usize = 256 * 1024;
const MAX_PROJECTS: usize = 50;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RecentAccess {
    schema_version: u8,
    projects: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    id: String,
    accessed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external: Option<ExternalProject>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original_document_id: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExternalProject {
    pub(crate) path: String,
    pub(crate) source_document_id: String,
}

impl ExternalProject {
    pub(crate) fn valid(&self) -> bool {
        let path = Path::new(&self.path);
        self.path.len() <= 4096
            && !self.path.contains('\0')
            && path.is_absolute()
            && path
                .components()
                .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("drawcanvas") || ext.eq_ignore_ascii_case("json")
                })
            // Source ids are document data, never managed path components.
            // Main accepts non-UUID ids too; only native ids must be UUID v4.
            && !self.source_document_id.is_empty()
            && self.source_document_id.chars().count() <= 128
    }
}

impl RecentAccess {
    pub(crate) fn empty() -> Self {
        Self {
            schema_version: 1,
            projects: Vec::new(),
        }
    }

    /// Reject unknown/future/corrupt metadata without replacing the original.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, ()> {
        let value = json::parse_bounded(bytes, MAX_BYTES, 8).map_err(|_| ())?;
        let index: Self = serde_json::from_value(value).map_err(|_| ())?;
        if index.schema_version != 1 || index.projects.len() > MAX_PROJECTS {
            return Err(());
        }
        let mut ids = BTreeSet::new();
        for project in &index.projects {
            let id = Uuid::parse_str(&project.id).map_err(|_| ())?;
            if id.get_version() != Some(Version::Random)
                || !ids.insert(&project.id)
                || project.accessed_at.len() > 100
                || parse_timestamp_millis(&project.accessed_at).is_none()
                || project
                    .external
                    .as_ref()
                    .is_some_and(|source| !source.valid())
                || project
                    .original_document_id
                    .as_ref()
                    .is_some_and(|id| id.is_empty() || id.chars().count() > 128)
            {
                return Err(());
            }
        }
        Ok(index)
    }

    pub(crate) fn effective_time<'a>(&'a self, id: &str, modified: &'a str) -> &'a str {
        match self.projects.iter().find(|project| project.id == id) {
            Some(project) if timestamp(&project.accessed_at) > timestamp(modified) => {
                &project.accessed_at
            }
            _ => modified,
        }
    }

    pub(crate) fn record(&mut self, id: String, accessed_at: String) {
        let accessed_at = self.effective_time(&id, &accessed_at).to_owned();
        let external = self.external(&id).cloned();
        let original_document_id = self
            .projects
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.original_document_id.clone())
            .or_else(|| {
                external
                    .as_ref()
                    .filter(|source| source.source_document_id != id)
                    .map(|source| source.source_document_id.clone())
            });
        self.projects.retain(|project| project.id != id);
        self.projects.insert(
            0,
            Entry {
                id,
                accessed_at,
                external,
                original_document_id,
            },
        );
        self.projects
            .sort_by_key(|entry| std::cmp::Reverse(timestamp(&entry.accessed_at)));
        self.projects.truncate(MAX_PROJECTS);
    }

    pub(crate) fn external(&self, id: &str) -> Option<&ExternalProject> {
        self.projects
            .iter()
            .find(|entry| entry.id == id)?
            .external
            .as_ref()
    }

    pub(crate) fn external_entries(&self) -> impl Iterator<Item = (&str, &ExternalProject)> {
        self.projects.iter().filter_map(|entry| {
            entry
                .external
                .as_ref()
                .map(|source| (entry.id.as_str(), source))
        })
    }

    pub(crate) fn attach(&mut self, id: &str, source: ExternalProject) {
        if let Some(entry) = self.projects.iter_mut().find(|entry| entry.id == id) {
            // Keep the initial source identity when export replaces the path
            // with a file containing the remapped native id.
            if entry.original_document_id.is_none() && source.source_document_id != id {
                entry.original_document_id = Some(source.source_document_id.clone());
            }
            entry.external = Some(source);
        }
    }

    pub(crate) fn source_targets<'a>(
        &'a self,
        source_id: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        self.projects
            .iter()
            .filter(move |entry| {
                entry.original_document_id.as_deref() == Some(source_id)
                    || entry
                        .external
                        .as_ref()
                        .is_some_and(|source| source.source_document_id == source_id)
            })
            .map(|entry| entry.id.as_str())
    }

    pub(crate) fn external_confirmation(&self, id: &str) -> Option<Vec<u8>> {
        let entry = self
            .projects
            .iter()
            .find(|entry| entry.id == id && entry.external.is_some())?;
        serde_json::to_vec(entry).ok()
    }

    pub(crate) fn forget(&mut self, id: &str) -> bool {
        let previous = self.projects.len();
        self.projects.retain(|entry| entry.id != id);
        self.projects.len() != previous
    }

    pub(crate) fn rank(&self, id: &str) -> usize {
        self.projects
            .iter()
            .position(|entry| entry.id == id)
            .unwrap_or(usize::MAX)
    }

    pub(crate) fn serialize(&self) -> Result<Vec<u8>, serde_json::Error> {
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

pub(crate) fn timestamp(value: &str) -> i64 {
    parse_timestamp_millis(value).unwrap_or(0)
}

/// Display/order timestamps only. Task deadlines keep their stricter parser.
/// Accept RFC3339 fractions and explicit offsets without assuming a local zone.
pub(crate) fn parse_timestamp_millis(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    if !(20..=100).contains(&bytes.len()) || !value.is_ascii() {
        return None;
    }
    let mut position = 19;
    let mut millis = [b'0'; 3];
    if bytes.get(position) == Some(&b'.') {
        position += 1;
        let start = position;
        while bytes.get(position).is_some_and(u8::is_ascii_digit) {
            position += 1;
        }
        if position == start {
            return None;
        }
        for (index, digit) in bytes[start..position].iter().take(3).enumerate() {
            millis[index] = *digit;
        }
    }
    let suffix = &value[position..];
    let offset = match suffix {
        "Z" => 0,
        _ if suffix.len() == 6
            && matches!(suffix.as_bytes()[0], b'+' | b'-')
            && suffix.as_bytes()[3] == b':' =>
        {
            let hours: i64 = suffix[1..3].parse().ok()?;
            let minutes: i64 = suffix[4..6].parse().ok()?;
            if hours > 23
                || minutes > 59
                || !suffix.as_bytes()[1..3]
                    .iter()
                    .chain(&suffix.as_bytes()[4..6])
                    .all(u8::is_ascii_digit)
            {
                return None;
            }
            let amount = (hours * 60 + minutes) * 60_000;
            if suffix.starts_with('-') {
                -amount
            } else {
                amount
            }
        }
        _ => return None,
    };
    let canonical = format!("{}.{}Z", &value[..19], std::str::from_utf8(&millis).ok()?);
    crate::task_store::parse_timestamp_millis(&canonical)?.checked_sub(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_index_is_bounded_unique_and_never_moves_time_backwards() {
        let mut index = RecentAccess::empty();
        for number in 1..=55 {
            index.record(
                format!("00000000-0000-4000-8000-{number:012}"),
                crate::runtime::format_rfc3339_millis(number * 1000),
            );
        }
        let id = "00000000-0000-4000-8000-000000000055";
        index.record(id.into(), crate::runtime::format_rfc3339_millis(1));
        assert_eq!(index.projects.len(), 50);
        assert_eq!(index.projects[0].id, id);
        assert_eq!(index.projects[0].accessed_at, "1970-01-01T00:00:55.000Z");
        let tied = "00000000-0000-4000-8000-000000000054";
        index.record(tied.into(), "1970-01-01T00:00:55.000Z".into());
        assert_eq!(
            index.projects[0].id, tied,
            "same-time access keeps most recently touched first"
        );
        assert!(
            !index
                .projects
                .iter()
                .any(|entry| entry.id.ends_with("000000000001"))
        );
        assert_eq!(
            RecentAccess::parse(&index.serialize().unwrap())
                .unwrap()
                .projects
                .len(),
            50
        );
    }

    #[test]
    fn external_references_are_optional_and_restricted_to_valid_project_paths() {
        let legacy = br#"{"schemaVersion":1,"projects":[{"id":"00000000-0000-4000-8000-000000000001","accessedAt":"2026-01-01T00:00:00Z"}]}"#;
        let mut index = RecentAccess::parse(legacy).unwrap();
        let id = "00000000-0000-4000-8000-000000000001";
        assert!(index.external(id).is_none());
        let valid = ExternalProject {
            path: "/private/tmp/test.drawcanvas".into(),
            source_document_id: id.into(),
        };
        assert!(valid.valid());
        index.attach(id, valid.clone());
        let bytes = index.serialize().unwrap();
        let parsed = RecentAccess::parse(&bytes).unwrap();
        assert_eq!(parsed.external(id).unwrap().path, valid.path);
        for path in [
            "relative.drawcanvas",
            "/private/tmp/../test.drawcanvas",
            "/private/tmp/test.txt",
            "/private/tmp/test\0.drawcanvas",
        ] {
            assert!(
                !ExternalProject {
                    path: path.into(),
                    ..valid.clone()
                }
                .valid()
            );
        }
        assert!(
            !ExternalProject {
                source_document_id: String::new(),
                ..valid
            }
            .valid()
        );
        let non_uuid = ExternalProject {
            path: "/private/tmp/test.drawcanvas".into(),
            source_document_id: "legacy-canvas/../画布".into(),
        };
        assert!(non_uuid.valid(), "source ids are data, never paths");
        assert!(
            !ExternalProject {
                source_document_id: "画".repeat(129),
                ..non_uuid
            }
            .valid()
        );
        assert!(index.forget(id));
        assert!(index.external_entries().next().is_none());
    }

    #[test]
    fn display_dates_accept_offsets_and_fractional_seconds_without_changing_task_dates() {
        let midnight = parse_timestamp_millis("2026-01-01T00:00:00.000Z").unwrap();
        for (date, elapsed) in [
            ("2026-01-01T00:00:00Z", 0),
            ("2026-01-01T09:00:00+09:00", 0),
            ("2025-12-31T19:00:00-05:00", 0),
            ("2026-01-01T00:00:00.1Z", 100),
            ("2026-01-01T00:00:00.123456789Z", 123),
        ] {
            assert_eq!(
                parse_timestamp_millis(date),
                Some(midnight + elapsed),
                "{date}"
            );
        }
        for date in [
            "2026-02-30T00:00:00Z",
            "2026-01-01T00:00:00+24:00",
            "2026-01-01T00:00:00+01:60",
            "2026-01-01T00:00:00",
            "2026-01-01T00:00:00.Z",
            "你好你好你好你好你好",
        ] {
            assert_eq!(parse_timestamp_millis(date), None, "{date}");
        }
        assert!(crate::task_store::parse_timestamp_millis("2026-01-01T09:00:00+09:00").is_none());
    }

    #[test]
    fn access_index_rejects_ambiguous_future_and_unbounded_metadata() {
        for bytes in [
            br#"{"schemaVersion":2,"projects":[]}"#.as_slice(),
            br#"{"schemaVersion":1,"schemaVersion":1,"projects":[]}"#,
            br#"{"schemaVersion":1,"projects":[],"externalPath":"/arbitrary"}"#,
            br#"{"schemaVersion":1,"projects":[{"id":"bad","accessedAt":"2026-01-01T00:00:00Z"}]}"#,
            br#"{"schemaVersion":1,"projects":[{"id":"00000000-0000-4000-8000-000000000001","accessedAt":"invalid"}]}"#,
        ] { assert!(RecentAccess::parse(bytes).is_err()); }
        assert!(RecentAccess::parse(&vec![b' '; MAX_BYTES + 1]).is_err());
        let entry = serde_json::json!({"id":"00000000-0000-4000-8000-000000000001", "accessedAt":"2026-01-01T00:00:00Z"});
        let duplicate = serde_json::json!({"schemaVersion":1,"projects":[entry.clone(),entry]});
        assert!(RecentAccess::parse(&serde_json::to_vec(&duplicate).unwrap()).is_err());
    }
}
