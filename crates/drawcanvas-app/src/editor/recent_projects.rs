//! App-scoped project metadata, with explicit loading/error/partial states.
//! Listing never participates in document revisions or save/close counts.

use super::model::{RecentDocumentsView, RecentProjectView};
use std::collections::BTreeMap;

/// Same first available name as main's `nextUntitledCanvasName`.
pub(super) fn next_untitled_name<'a>(names: impl Iterator<Item = &'a str>, now_ms: u128) -> String {
    let names: std::collections::BTreeSet<_> = names.map(str::trim).collect();
    if !names.contains("未命名画布") {
        return String::from("未命名画布");
    }
    for index in 2..=10_000 {
        let name = format!("未命名画布 {index}");
        if !names.contains(name.as_str()) {
            return name;
        }
    }
    format!("未命名画布 {now_ms}")
}

pub(super) fn modified_label(project: &RecentProjectView, now_ms: i64) -> String {
    let Some(modified) = project.updated_at_millis else {
        return String::from("时间未知");
    };
    let minutes = now_ms.saturating_sub(modified).max(0) / 60_000;
    if minutes < 1 {
        String::from("刚刚")
    } else if minutes < 60 {
        format!("{minutes} 分钟前")
    } else if minutes < 24 * 60 {
        format!("{} 小时前", minutes / 60)
    } else if minutes < 7 * 24 * 60 {
        format!("{} 天前", minutes / (24 * 60))
    } else {
        format!(
            "{} UTC",
            project
                .updated_at
                .chars()
                .take(16)
                .collect::<String>()
                .replace('T', " ")
        )
    }
}

#[derive(Default)]
pub(super) struct RecentProjects {
    pub request: Option<u64>,
    pub listing: Option<RecentDocumentsView>,
    pub error: Option<String>,
    pub menu: Option<String>,
    pub delete_request: Option<PendingDeletion>,
    pub delete_error: Option<String>,
    pub delete_unconfirmed: Option<RecentProjectView>,
    pub access_requests: BTreeMap<u64, PendingAccess>,
    pub access_failures: BTreeMap<String, AccessFailure>,
}

pub(super) struct PendingAccess {
    pub document_id: String,
    pub opened: bool,
}

pub(super) struct AccessFailure {
    pub opened: bool,
    pub message: String,
}

pub(super) struct PendingDeletion {
    pub request_id: u64,
    pub project: RecentProjectView,
    pub source_epoch: u64,
}

impl RecentProjects {
    pub fn accept(&mut self, request: u64, result: Result<RecentDocumentsView, String>) -> bool {
        if self.request != Some(request) {
            return false;
        }
        self.request = None;
        match result {
            Ok(listing) => {
                self.listing = Some(listing);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
        true
    }

    pub fn count_label(&self) -> String {
        if self.request.is_some() {
            return String::from("正在读取最近项目…");
        }
        if self.error.is_some() {
            return String::from("最近项目读取失败");
        }
        match &self.listing {
            Some(listing) if !listing.complete => String::from("仅显示部分项目"),
            Some(listing) if listing.unreadable_count > 0 => format!(
                "{} 个项目可读取 · {} 个无法读取",
                listing.readable_count, listing.unreadable_count
            ),
            Some(listing) => format!("{} 个本地项目", listing.readable_count),
            None => String::from("最近项目尚未读取"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untitled_names_match_main_and_reuse_the_first_gap() {
        assert_eq!(next_untitled_name([].into_iter(), 42), "未命名画布");
        assert_eq!(
            next_untitled_name([" 未命名画布 ", "未命名画布 3"].into_iter(), 42),
            "未命名画布 2"
        );
        let names: Vec<_> = std::iter::once(String::from("未命名画布"))
            .chain((2..=10_000).map(|i| format!("未命名画布 {i}")))
            .collect();
        assert_eq!(
            next_untitled_name(names.iter().map(String::as_str), 42),
            "未命名画布 42"
        );
    }

    fn listing(complete: bool) -> RecentDocumentsView {
        RecentDocumentsView {
            projects: Vec::new(),
            readable_count: 0,
            unreadable_count: 0,
            complete,
            access_warning: None,
        }
    }

    #[test]
    fn failed_refresh_keeps_confirmed_rows_and_rejects_late_results() {
        let mut state = RecentProjects {
            request: Some(7),
            ..Default::default()
        };
        assert!(!state.accept(6, Ok(listing(true))));
        assert_eq!(state.request, Some(7));
        assert!(state.accept(7, Ok(listing(true))));
        state
            .listing
            .as_mut()
            .unwrap()
            .projects
            .push(RecentProjectView {
                document_id: String::from("project-1"),
                file_sha256: "0".repeat(64),
                external_sha256: None,
                external_file: false,
                name: String::from("已确认画布"),
                updated_at: String::from("2026-12-04T00:00:00.000Z"),
                updated_at_millis: Some(0),
                node_count: 4,
                colors: vec![String::from("#aaff00")],
            });
        state.request = Some(8);
        assert!(!state.accept(7, Ok(listing(false))));
        assert!(state.accept(8, Err(String::from("IO_ERROR"))));
        assert!(state.listing.as_ref().unwrap().complete);
        assert_eq!(
            state.listing.as_ref().unwrap().projects[0].name,
            "已确认画布"
        );
        assert!(state.error.is_some());
        assert_eq!(state.count_label(), "最近项目读取失败");
        state.request = Some(9);
        assert!(state.accept(9, Ok(listing(true))));
        assert!(state.error.is_none());
        assert_eq!(state.count_label(), "0 个本地项目");
    }

    #[test]
    fn incomplete_and_unreadable_are_not_successful_empty_lists() {
        let mut state = RecentProjects {
            listing: Some(listing(false)),
            ..Default::default()
        };
        assert_eq!(state.count_label(), "仅显示部分项目");
        state.listing.as_mut().unwrap().complete = true;
        state.listing.as_mut().unwrap().unreadable_count = 2;
        assert_eq!(state.count_label(), "0 个项目可读取 · 2 个无法读取");
    }

    #[test]
    fn modified_time_matches_recent_project_relative_labels() {
        let mut project = RecentProjectView {
            document_id: String::from("project-1"),
            file_sha256: "0".repeat(64),
            external_sha256: None,
            external_file: false,
            name: String::new(),
            updated_at: String::from("2026-12-04T00:00:00.000Z"),
            updated_at_millis: Some(1_000_000_000),
            node_count: 0,
            colors: Vec::new(),
        };
        let base = project.updated_at_millis.unwrap();
        for (elapsed, label) in [
            (-1, "刚刚"),
            (59_999, "刚刚"),
            (60_000, "1 分钟前"),
            (3_600_000, "1 小时前"),
            (86_400_000, "1 天前"),
        ] {
            assert_eq!(modified_label(&project, base + elapsed), label);
        }
        project.updated_at_millis = None;
        assert_eq!(modified_label(&project, base), "时间未知");
    }
}
