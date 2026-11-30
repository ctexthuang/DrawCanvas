//! Original React application shell: seven page ids and their sidebar icons.
//!
//! Only icons that exist in the pinned Ely `IconName` enum are used directly;
//! the remaining original Lucide glyphs are served from the app asset source
//! under `app-icons/` (see `app_assets.rs`).

use ely_core::{
    primitives::{Icon, IconName},
    theme::IconSize,
};

pub const SIDEBAR_WIDTH: f32 = 248.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AppPage {
    Home,
    History,
    Gallery,
    Resources,
    Models,
    Settings,
    Canvas,
}

pub const PRIMARY_NAV: [AppPage; 4] = [
    AppPage::Home,
    AppPage::History,
    AppPage::Gallery,
    AppPage::Resources,
];
pub const SETTINGS_NAV: [AppPage; 2] = [AppPage::Models, AppPage::Settings];

impl AppPage {
    pub fn label(self) -> &'static str {
        match self {
            AppPage::Home => "文件",
            AppPage::History => "生成历史",
            AppPage::Gallery => "图片库",
            AppPage::Resources => "资源管理器",
            AppPage::Models => "模型设置",
            AppPage::Settings => "系统设置",
            AppPage::Canvas => "无限画布",
        }
    }
}

/// One sidebar glyph. `Layers3` in the React source is an alias of Lucide
/// `Layers`, so the bundled `IconName::Layers` is the same graphic.
pub fn page_icon(page: AppPage) -> Icon {
    match page {
        AppPage::Home => Icon::from_path("app-icons/folder-kanban.svg"),
        AppPage::History => Icon::new(IconName::History),
        AppPage::Gallery => Icon::from_path("app-icons/images.svg"),
        AppPage::Resources => Icon::from_path("app-icons/boxes.svg"),
        AppPage::Models => Icon::new(IconName::SlidersHorizontal),
        AppPage::Settings => Icon::from_path("app-icons/settings-2.svg"),
        AppPage::Canvas => Icon::new(IconName::Frame),
    }
}

pub fn workspace_icon() -> Icon {
    Icon::new(IconName::Layers).size(IconSize::Sm)
}

pub fn clock_icon() -> Icon {
    Icon::from_path("app-icons/clock-3.svg").size(IconSize::Xs)
}
