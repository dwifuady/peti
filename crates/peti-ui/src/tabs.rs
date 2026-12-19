use std::collections::HashSet;

use chrono::Utc;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use peti_core::s3::ObjectEntry;
use peti_core::storage::BrowseTab;
use studio_shell::theme::{ArcSpaceTheme, StudioPalette};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortColumn {
    #[default]
    Name,
    Size,
    Modified,
    StorageClass,
}

#[derive(Debug, Clone)]
pub struct TabState {
    pub id: String,
    pub space_id: String,
    pub bucket: Option<String>,
    pub prefix: String,
    pub title: String,
    pub entries: Vec<ObjectEntry>,
    pub selected_keys: HashSet<String>,
    pub selection_anchor: Option<String>,
    pub sort_col: SortColumn,
    pub sort_asc: bool,
    pub filter_text: String,
    pub is_loading: bool,
    pub last_error: Option<String>,
}

pub fn derive_tab_title(bucket: Option<&str>, prefix: &str) -> String {
    let Some(b) = bucket.filter(|s| !s.is_empty()) else {
        return "New Tab".to_string();
    };
    let clean_prefix = prefix.trim_matches('/');
    if clean_prefix.is_empty() {
        b.to_string()
    } else {
        let leaf = clean_prefix.rsplit('/').next().unwrap_or(clean_prefix);
        format!("{b} / {leaf}")
    }
}

impl TabState {
    pub fn new(space_id: String, bucket: Option<String>, prefix: String) -> Self {
        let title = derive_tab_title(bucket.as_deref(), &prefix);
        Self {
            id: Uuid::new_v4().to_string(),
            space_id,
            bucket,
            prefix,
            title,
            entries: Vec::new(),
            selected_keys: HashSet::new(),
            selection_anchor: None,
            sort_col: SortColumn::Name,
            sort_asc: true,
            filter_text: String::new(),
            is_loading: false,
            last_error: None,
        }
    }

    pub fn from_browse_tab(tab: BrowseTab) -> Self {
        let bucket = (!tab.bucket.is_empty()).then_some(tab.bucket);
        let title = if tab.title.trim().is_empty() {
            derive_tab_title(bucket.as_deref(), &tab.prefix)
        } else {
            tab.title
        };
        Self {
            id: tab.id,
            space_id: tab.space_id,
            bucket,
            prefix: tab.prefix,
            title,
            entries: Vec::new(),
            selected_keys: HashSet::new(),
            selection_anchor: None,
            sort_col: SortColumn::Name,
            sort_asc: true,
            filter_text: String::new(),
            is_loading: false,
            last_error: None,
        }
    }

    pub fn to_browse_tab(&self, sort_order: i64, is_active: bool) -> BrowseTab {
        BrowseTab {
            id: self.id.clone(),
            space_id: self.space_id.clone(),
            bucket: self.bucket.clone().unwrap_or_default(),
            prefix: self.prefix.clone(),
            title: self.title.clone(),
            sort_order,
            is_active,
            updated_at: Utc::now(),
        }
    }

    pub fn refresh_title(&mut self) {
        self.title = derive_tab_title(self.bucket.as_deref(), &self.prefix);
    }
}

#[derive(Debug, Clone)]
pub enum TabBarAction {
    Select(String),
    Close(String),
    NewTab,
}

pub fn render_tab_bar(
    tabs: &[TabState],
    active_tab_id: Option<&str>,
    is_protected: bool,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    on_action: impl Fn(TabBarAction, &mut Window, &mut gpui_kit::App) + Clone + 'static,
) -> AnyElement {
    let cb_new = on_action.clone();
    let can_close = tabs.len() > 1;

    h_flex()
        .id("workspace-tab-bar")
        .h(px(36.0))
        .w_full()
        .flex_shrink_0()
        .px(px(8.0))
        .gap(px(4.0))
        .items_center()
        .bg(arc.canvas_surface)
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            div()
                .id("workspace-tabs-scroll")
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_x_scroll()
                .flex()
                .items_center()
                .gap(px(4.0))
                .children(tabs.iter().map(|tab| {
                    let is_active = active_tab_id == Some(tab.id.as_str());
                    let id_sel = tab.id.clone();
                    let id_close = tab.id.clone();
                    let cb_sel = on_action.clone();
                    let cb_close = on_action.clone();

                    h_flex()
                        .id(SharedString::from(format!("ws-tab-{}", tab.id)))
                        .h(px(26.0))
                        .max_w(px(220.0))
                        .pl(px(9.0))
                        .pr(if can_close { px(4.0) } else { px(9.0) })
                        .rounded(px(7.0))
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .cursor_pointer()
                        .when(is_active, |el| {
                            el.bg(arc.canvas_bg)
                                .border_1()
                                .border_color(arc.space_accent.opacity(0.45))
                                .text_color(palette.text_primary)
                        })
                        .when(!is_active, |el| {
                            el.text_color(palette.text_secondary)
                                .hover(|s| s.bg(palette.subtle_hover))
                        })
                        .on_click(move |_, window, cx| {
                            cb_sel(TabBarAction::Select(id_sel.clone()), window, cx);
                        })
                        .child(
                            Icon::new(if tab.bucket.is_some() {
                                IconName::HardDrive
                            } else {
                                IconName::Folder
                            })
                            .size(px(11.5))
                            .text_color(if is_active {
                                arc.space_accent
                            } else {
                                palette.text_muted
                            }),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(if is_active {
                                    gpui_kit::FontWeight::SEMIBOLD
                                } else {
                                    gpui_kit::FontWeight::MEDIUM
                                })
                                .truncate()
                                .child(tab.title.clone()),
                        )
                        .when(can_close, |el| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!("ws-tab-close-{}", tab.id)))
                                    .size(px(18.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(palette.subtle_fill))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        cb_close(TabBarAction::Close(id_close.clone()), window, cx);
                                    })
                                    .child(
                                        Icon::new(IconName::X)
                                            .size(px(10.5))
                                            .text_color(palette.text_muted),
                                    ),
                            )
                        })
                })),
        )
        .child(
            div()
                .id("ws-tab-new")
                .size(px(26.0))
                .flex_shrink_0()
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(palette.subtle_hover))
                .on_click(move |_, window, cx| {
                    cb_new(TabBarAction::NewTab, window, cx);
                })
                .child(
                    Icon::new(IconName::Plus)
                        .size(px(13.0))
                        .text_color(palette.text_secondary),
                ),
        )
        .when(is_protected, |bar| {
            bar.child(
                h_flex()
                    .flex_shrink_0()
                    .h(px(22.0))
                    .px(px(8.0))
                    .rounded_full()
                    .bg(palette.warning.opacity(0.16))
                    .border_1()
                    .border_color(palette.warning.opacity(0.6))
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        Icon::new(IconName::Shield)
                            .size(px(11.0))
                            .text_color(palette.warning),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.warning)
                            .child("Protected"),
                    ),
            )
        })
        .into_any_element()
}
