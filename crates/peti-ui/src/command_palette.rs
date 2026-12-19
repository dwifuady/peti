use gpui_kit::assets::IconName;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Entity, Hsla, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use peti_core::storage::{Bookmark, Space};
use studio_shell::palette::{
    PaletteShellProps, child_index_for_sectioned_item, render_palette_shell, score_palette_match,
};
use studio_shell::theme::{ArcSpaceTheme, StudioPalette};

use crate::theme::parse_hex_color;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaletteSection {
    Buckets,
    Bookmarks,
    Spaces,
    Actions,
}

impl PaletteSection {
    pub const fn heading(self) -> &'static str {
        match self {
            Self::Buckets => "BUCKETS",
            Self::Bookmarks => "BOOKMARKS",
            Self::Spaces => "SPACES",
            Self::Actions => "ACTIONS",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    OpenBucket(String),
    OpenBookmark { bucket: String, prefix: String },
    SwitchSpace(String),
    UploadFiles,
    UploadFolder,
    NewFolder,
    NewTab,
    CloseTab,
    GeneratePresignedUrl,
    Reauthenticate,
    ToggleDrawer,
    ToggleInspector,
    ToggleTransfers,
    OpenSettings,
}

#[derive(Debug, Clone)]
pub struct PaletteItem {
    #[allow(dead_code)]
    pub id: String,
    pub section: PaletteSection,
    pub title: String,
    pub subtitle: Option<String>,
    pub shortcut: Option<&'static str>,
    pub icon: IconName,
    pub icon_tint: Option<Hsla>,
    pub keywords: String,
    pub action: PaletteAction,
}

pub struct PaletteSnapshot {
    pub buckets: Vec<String>,
    pub selected_bucket: Option<String>,
    pub bookmarks: Vec<Bookmark>,
    pub spaces: Vec<Space>,
    pub active_space_id: Option<String>,
    pub has_selected_file: bool,
    pub has_bucket: bool,
    pub can_close_tab: bool,
}

pub struct CommandPaletteState {
    pub input: Entity<InputState>,
    pub scroll_handle: ScrollHandle,
    pub selected_idx: usize,
}

impl CommandPaletteState {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Jump to bucket, bookmark, space, or action…")
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        Self {
            input,
            scroll_handle: ScrollHandle::new(),
            selected_idx: 0,
        }
    }

    pub fn move_selection(&mut self, delta: isize, item_count: usize, sections: &[PaletteSection]) {
        if item_count == 0 {
            self.selected_idx = 0;
            return;
        }
        let next = (self.selected_idx as isize + delta).rem_euclid(item_count as isize) as usize;
        self.selected_idx = next;
        let child_ix = child_index_for_sectioned_item(sections.iter().copied(), next);
        self.scroll_handle.scroll_to_item(child_ix);
    }
}

pub fn build_palette_items(snapshot: &PaletteSnapshot, raw_query: &str) -> Vec<PaletteItem> {
    let query_lower = raw_query.trim().to_ascii_lowercase();
    let mut candidates = Vec::new();

    for bucket in &snapshot.buckets {
        let is_cur = snapshot.selected_bucket.as_deref() == Some(bucket.as_str());
        candidates.push(PaletteItem {
            id: format!("bucket:{bucket}"),
            section: PaletteSection::Buckets,
            title: bucket.clone(),
            subtitle: Some(if is_cur {
                "Current bucket".to_string()
            } else {
                "Open bucket".to_string()
            }),
            shortcut: None,
            icon: IconName::HardDrive,
            icon_tint: None,
            keywords: "bucket s3 list browse".to_string(),
            action: PaletteAction::OpenBucket(bucket.clone()),
        });
    }

    for bm in &snapshot.bookmarks {
        candidates.push(PaletteItem {
            id: format!("bm:{}", bm.id),
            section: PaletteSection::Bookmarks,
            title: bm.label.clone(),
            subtitle: Some(format!("s3://{}/{}", bm.bucket, bm.prefix)),
            shortcut: None,
            icon: IconName::Pin,
            icon_tint: None,
            keywords: format!("bookmark pin {} {}", bm.bucket, bm.prefix),
            action: PaletteAction::OpenBookmark {
                bucket: bm.bucket.clone(),
                prefix: bm.prefix.clone(),
            },
        });
    }

    for sp in &snapshot.spaces {
        let is_active = snapshot.active_space_id.as_deref() == Some(sp.id.as_str());
        candidates.push(PaletteItem {
            id: format!("space:{}", sp.id),
            section: PaletteSection::Spaces,
            title: sp.name.clone(),
            subtitle: Some(if is_active {
                format!("Active · {}", sp.auth_mode.label())
            } else {
                format!("Switch Space · {}", sp.auth_mode.label())
            }),
            shortcut: None,
            icon: if sp.is_protected {
                IconName::Shield
            } else {
                IconName::Cloud
            },
            icon_tint: Some(parse_hex_color(&sp.color)),
            keywords: format!("space account switch {}", sp.auth_mode.label()),
            action: PaletteAction::SwitchSpace(sp.id.clone()),
        });
    }

    let mut actions = vec![
        (
            "new-tab",
            "New Tab",
            Some("Ctrl+T"),
            IconName::Plus,
            "tab open create",
            PaletteAction::NewTab,
        ),
        (
            "reauth",
            "Re-authenticate / Refresh Session",
            None,
            IconName::RefreshCw,
            "login sso token credentials refresh auth",
            PaletteAction::Reauthenticate,
        ),
        (
            "toggle-drawer",
            "Toggle Drawer",
            None,
            IconName::PanelLeft,
            "sidebar buckets bookmarks left",
            PaletteAction::ToggleDrawer,
        ),
        (
            "toggle-inspector",
            "Toggle Inspector",
            None,
            IconName::PanelRight,
            "preview metadata properties right panel",
            PaletteAction::ToggleInspector,
        ),
        (
            "toggle-transfers",
            "Toggle Transfer Queue",
            None,
            IconName::ArrowUpDown,
            "uploads downloads progress queue",
            PaletteAction::ToggleTransfers,
        ),
        (
            "settings",
            "Open Settings",
            None,
            IconName::Settings,
            "preferences theme appearance about",
            PaletteAction::OpenSettings,
        ),
    ];

    if snapshot.can_close_tab {
        actions.insert(
            1,
            (
                "close-tab",
                "Close Tab",
                Some("Ctrl+W"),
                IconName::X,
                "tab close",
                PaletteAction::CloseTab,
            ),
        );
    }

    if snapshot.has_bucket {
        actions.insert(
            0,
            (
                "new-folder",
                "New Folder",
                None,
                IconName::FolderPlus,
                "mkdir prefix create directory",
                PaletteAction::NewFolder,
            ),
        );
        actions.insert(
            0,
            (
                "upload-folder",
                "Upload Folder",
                None,
                IconName::FolderUp,
                "put directory recursive upload",
                PaletteAction::UploadFolder,
            ),
        );
        actions.insert(
            0,
            (
                "upload-files",
                "Upload Files",
                None,
                IconName::Upload,
                "put file upload",
                PaletteAction::UploadFiles,
            ),
        );
    }

    if snapshot.has_selected_file {
        actions.insert(
            0,
            (
                "presign",
                "Generate Presigned URL",
                None,
                IconName::Link,
                "share link sign temporary url",
                PaletteAction::GeneratePresignedUrl,
            ),
        );
    }

    for (id, title, shortcut, icon, kw, action) in actions {
        candidates.push(PaletteItem {
            id: format!("act:{id}"),
            section: PaletteSection::Actions,
            title: title.to_string(),
            subtitle: None,
            shortcut,
            icon,
            icon_tint: None,
            keywords: kw.to_string(),
            action,
        });
    }

    let mut scored: Vec<(i32, usize, PaletteItem)> = candidates
        .into_iter()
        .enumerate()
        .filter_map(|(ord, item)| {
            score_palette_match(
                &query_lower,
                &item.title,
                item.subtitle.as_deref(),
                &item.keywords,
            )
            .map(|score| (score, ord, item))
        })
        .collect();

    if !query_lower.is_empty() {
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    }
    scored.into_iter().map(|(_, _, item)| item).collect()
}

pub fn render_command_palette(
    state: &CommandPaletteState,
    items: &[PaletteItem],
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    on_select: impl Fn(PaletteAction, &mut Window, &mut App) + Clone + 'static,
    on_key_down: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&gpui_kit::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let selected_idx = state.selected_idx.min(items.len().saturating_sub(1));
    let mut rows = Vec::new();
    let mut last_section: Option<PaletteSection> = None;

    for (ix, item) in items.iter().enumerate() {
        if last_section != Some(item.section) {
            last_section = Some(item.section);
            rows.push(
                div()
                    .px(px(10.0))
                    .pt(px(if rows.is_empty() { 4.0 } else { 10.0 }))
                    .pb(px(3.0))
                    .text_size(px(10.0))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(palette.text_muted)
                    .child(item.section.heading())
                    .into_any_element(),
            );
        }

        let is_selected = ix == selected_idx;
        let action = item.action.clone();
        let cb = on_select.clone();
        let icon_color = item.icon_tint.unwrap_or(if is_selected {
            arc.space_accent
        } else {
            palette.text_secondary
        });

        rows.push(
            h_flex()
                .id(SharedString::from(format!("pal-item-{ix}")))
                .h(px(36.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .cursor_pointer()
                .when(is_selected, |el| el.bg(arc.space_accent_soft))
                .when(!is_selected, |el| el.hover(|s| s.bg(palette.subtle_hover)))
                .on_click(move |_, window, cx| {
                    cb(action.clone(), window, cx);
                })
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(9.0))
                        .child(Icon::new(item.icon).size(px(14.0)).text_color(icon_color))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(if is_selected {
                                    gpui_kit::FontWeight::SEMIBOLD
                                } else {
                                    gpui_kit::FontWeight::MEDIUM
                                })
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(item.title.clone()),
                        )
                        .when_some(item.subtitle.clone(), |row, sub| {
                            row.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(11.0))
                                    .text_color(palette.text_muted)
                                    .truncate()
                                    .child(sub),
                            )
                        }),
                )
                .when_some(item.shortcut, |row, sc| {
                    row.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .bg(arc.palette_kbd_bg)
                            .text_size(px(10.0))
                            .text_color(palette.text_muted)
                            .child(sc),
                    )
                })
                .into_any_element(),
        );
    }

    render_palette_shell(
        PaletteShellProps {
            backdrop_id: "peti-palette-backdrop".into(),
            card_id: "peti-palette-card".into(),
            enter_id: "peti-palette-enter".into(),
            scroll_id: "peti-palette-scroll".into(),
            icon: IconName::Search,
            width: 580.0,
            max_height: 460.0,
            top_padding: 84.0,
            empty_text: "No matching buckets, bookmarks, spaces, or actions.".into(),
            footer_left: "↑↓ Navigate · Enter Select · Esc Close".into(),
            footer_right: format!("{} result(s)", items.len()).into(),
        },
        Some(&state.input),
        &state.scroll_handle,
        None,
        rows,
        arc,
        palette,
        on_key_down,
        on_dismiss,
    )
}
