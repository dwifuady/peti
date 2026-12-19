use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::EditorState;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use peti_core::preview::format_bytes;
use peti_core::s3::{ObjectEntry, ObjectHead, ObjectTag, ObjectVersionEntry, PresignTtl};
use studio_preview::{
    ImageViewerAction, ImageViewerState, PdfViewerAction, PdfViewerState, render_image_viewer,
    render_pdf_viewer,
};
use studio_shell::theme::{ArcSpaceTheme, StudioPalette};

use crate::theme::format_timestamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    Preview,
    Metadata,
}

pub enum InspectorContent {
    Empty,
    Loading,
    Error(String),
    Image {
        state: ImageViewerState,
        source_editor: Option<Entity<EditorState>>,
    },
    Pdf {
        state: PdfViewerState,
    },
    Text {
        language: String,
        content: String,
        truncated: bool,
        total_size: u64,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
        truncated: bool,
        total_size: u64,
    },
    BinarySummary {
        content_type: String,
        size: u64,
        etag: Option<String>,
        reason: String,
    },
}

#[derive(Default)]
pub enum AsyncLoadState<T> {
    #[default]
    Idle,
    Loading,
    Loaded(T),
    Unavailable(String),
}

pub struct InspectorState {
    pub generation: u64,
    pub tab: InspectorTab,
    pub selected: Option<(String, ObjectEntry)>, // (bucket, entry)
    pub content: InspectorContent,
    pub head: AsyncLoadState<ObjectHead>,
    pub tags: AsyncLoadState<Vec<ObjectTag>>,
    pub versions: AsyncLoadState<Vec<ObjectVersionEntry>>,
    pub quick_presign_ttl: Option<PresignTtl>,
    pub quick_presign_url: Option<String>,
    pub quick_presign_loading: bool,
    pub quick_presign_error: Option<String>,
}

impl Default for InspectorState {
    fn default() -> Self {
        Self {
            generation: 0,
            tab: InspectorTab::Preview,
            selected: None,
            content: InspectorContent::Empty,
            head: AsyncLoadState::Idle,
            tags: AsyncLoadState::Idle,
            versions: AsyncLoadState::Idle,
            quick_presign_ttl: None,
            quick_presign_url: None,
            quick_presign_loading: false,
            quick_presign_error: None,
        }
    }
}

impl InspectorState {
    pub fn raw_preview_bytes(&self) -> Option<(&[u8], &str)> {
        match &self.content {
            InspectorContent::Image { state, .. } => Some((
                state.raw_bytes.as_slice(),
                state.suggested_filename.as_str(),
            )),
            InspectorContent::Pdf { state } => Some((
                state.raw_bytes.as_slice(),
                state.suggested_filename.as_str(),
            )),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum InspectorAction {
    Close,
    SetTab(InspectorTab),
    DownloadSelected,
    CopyS3Uri,
    CopyHttpsUrl,
    CopyText { label: String, value: String },
    CopyPreviewText,
    QuickPresign(PresignTtl),
    OpenPresignModal,
    DownloadVersion { version_id: String, size_bytes: u64 },
    RestoreVersion { version_id: String },
    RefreshMetadata,
    Image(ImageViewerAction),
    Pdf(PdfViewerAction),
}

pub fn render_inspector_panel(
    state: &InspectorState,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    cx: &App,
    on_action: impl Fn(InspectorAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let cb_close = on_action.clone();
    let cb_copy = on_action.clone();
    let cb_https = on_action.clone();
    let cb_presign = on_action.clone();
    let cb_download = on_action.clone();
    let cb_tab_prev = on_action.clone();
    let cb_tab_meta = on_action.clone();

    v_flex()
        .id("object-inspector-panel")
        .w(px(396.0))
        .h_full()
        .flex_shrink_0()
        .bg(arc.canvas_surface)
        .border_l_1()
        .border_color(palette.hairline)
        // Header
        .child(
            h_flex()
                .h(px(38.0))
                .px(px(12.0))
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(palette.hairline_subtle)
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .flex_1()
                        .child(
                            Icon::new(IconName::Eye)
                                .size(px(13.5))
                                .text_color(arc.space_accent),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(
                                    state
                                        .selected
                                        .as_ref()
                                        .map(|(_, e)| e.display_name.clone())
                                        .unwrap_or_else(|| "Inspector".to_string()),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("inspector-close-btn")
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.subtle_hover))
                        .on_click(move |_, window, cx| {
                            cb_close(InspectorAction::Close, window, cx);
                        })
                        .child(
                            Icon::new(IconName::X)
                                .size(px(13.0))
                                .text_color(palette.text_secondary),
                        ),
                ),
        )
        // Quick action bar & Tab switcher when an object is selected
        .when(state.selected.is_some(), |col| {
            col.child(
                h_flex()
                    .flex_shrink_0()
                    .px(px(10.0))
                    .py(px(7.0))
                    .gap(px(5.0))
                    .flex_wrap()
                    .border_b_1()
                    .border_color(palette.hairline_subtle)
                    .child(
                        Button::new("inspector-download")
                            .primary()
                            .xsmall()
                            .label("Download")
                            .on_click(move |_, window, cx| {
                                cb_download(InspectorAction::DownloadSelected, window, cx);
                            }),
                    )
                    .child(
                        Button::new("inspector-copy-uri")
                            .outline()
                            .xsmall()
                            .label("s3://")
                            .on_click(move |_, window, cx| {
                                cb_copy(InspectorAction::CopyS3Uri, window, cx);
                            }),
                    )
                    .child(
                        Button::new("inspector-copy-https")
                            .outline()
                            .xsmall()
                            .label("HTTPS")
                            .on_click(move |_, window, cx| {
                                cb_https(InspectorAction::CopyHttpsUrl, window, cx);
                            }),
                    )
                    .child(
                        Button::new("inspector-presign-modal")
                            .outline()
                            .xsmall()
                            .label("Presign")
                            .on_click(move |_, window, cx| {
                                cb_presign(InspectorAction::OpenPresignModal, window, cx);
                            }),
                    ),
            )
            .child(
                h_flex()
                    .h(px(32.0))
                    .flex_shrink_0()
                    .px(px(10.0))
                    .gap(px(6.0))
                    .items_center()
                    .border_b_1()
                    .border_color(palette.hairline_subtle)
                    .child(render_inspector_tab_btn(
                        "insp-tab-preview",
                        "Preview",
                        state.tab == InspectorTab::Preview,
                        arc,
                        palette,
                        move |_, window, cx| {
                            cb_tab_prev(InspectorAction::SetTab(InspectorTab::Preview), window, cx);
                        },
                    ))
                    .child(render_inspector_tab_btn(
                        "insp-tab-metadata",
                        "Metadata & Properties",
                        state.tab == InspectorTab::Metadata,
                        arc,
                        palette,
                        move |_, window, cx| {
                            cb_tab_meta(
                                InspectorAction::SetTab(InspectorTab::Metadata),
                                window,
                                cx,
                            );
                        },
                    )),
            )
        })
        // Body
        .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(
            if state.selected.is_none() {
                render_empty_inspector(palette)
            } else {
                match state.tab {
                    InspectorTab::Preview => {
                        render_preview_body(state, arc, palette, cx, on_action)
                    }
                    InspectorTab::Metadata => {
                        render_metadata_body(state, arc, palette, cx, on_action)
                    }
                }
            },
        ))
        .into_any_element()
}

fn render_inspector_tab_btn(
    id: &'static str,
    label: &'static str,
    active: bool,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .px(px(9.0))
        .py(px(3.5))
        .rounded(px(5.0))
        .cursor_pointer()
        .text_size(px(11.0))
        .font_weight(if active {
            gpui_kit::FontWeight::SEMIBOLD
        } else {
            gpui_kit::FontWeight::MEDIUM
        })
        .when(active, |el| {
            el.bg(arc.space_accent_soft).text_color(arc.space_accent)
        })
        .when(!active, |el| {
            el.text_color(palette.text_secondary)
                .hover(|s| s.bg(palette.subtle_hover))
        })
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

fn render_empty_inspector(palette: StudioPalette) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .p(px(20.0))
        .gap(px(8.0))
        .child(
            Icon::new(IconName::Eye)
                .size(px(22.0))
                .text_color(palette.text_muted),
        )
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(palette.text_secondary)
                .child("Select an object to inspect"),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child("Images, PDFs, JSON, YAML, text, and CSV/TSV/JSONL are previewed safely with bounded range requests."),
        )
        .into_any_element()
}

fn render_preview_body(
    state: &InspectorState,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    cx: &App,
    on_action: impl Fn(InspectorAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let mono_font = cx.theme().mono_font_family.clone();

    match &state.content {
        InspectorContent::Empty => render_empty_inspector(palette),

        InspectorContent::Loading => v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(Spinner::new())
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child("Loading preview…"),
            )
            .into_any_element(),

        InspectorContent::Error(err) => v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(20.0))
            .gap(px(8.0))
            .child(
                Icon::new(IconName::CircleAlert)
                    .size(px(22.0))
                    .text_color(palette.danger),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(palette.text_primary)
                    .child("Preview failed"),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(err.clone()),
            )
            .into_any_element(),

        InspectorContent::Image {
            state: img_state,
            source_editor,
        } => {
            let cb = on_action;
            render_image_viewer(
                img_state,
                source_editor.as_ref(),
                arc,
                palette,
                cx,
                move |action, window, cx| cb(InspectorAction::Image(action), window, cx),
            )
        }

        InspectorContent::Pdf { state: pdf_state } => {
            let cb = on_action;
            render_pdf_viewer(pdf_state, arc, palette, cx, move |action, window, cx| {
                cb(InspectorAction::Pdf(action), window, cx)
            })
        }

        InspectorContent::Text {
            language,
            content,
            truncated,
            total_size,
        } => {
            let cb_copy = on_action;
            let lines: Vec<&str> = content.lines().collect();
            let line_num_w = if lines.len() >= 1000 { 42.0 } else { 32.0 };
            v_flex()
                .size_full()
                .child(
                    h_flex()
                        .h(px(30.0))
                        .px(px(10.0))
                        .flex_shrink_0()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .border_b_1()
                        .border_color(palette.hairline_subtle)
                        .bg(arc.canvas_bg)
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .bg(arc.space_accent_soft)
                                        .font_family(mono_font.clone())
                                        .text_size(px(10.0))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(arc.space_accent)
                                        .child(language.to_uppercase()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(palette.text_muted)
                                        .child("Read-only"),
                                )
                                .when(*truncated, |row| {
                                    row.child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(palette.warning)
                                            .child(format!(
                                                "Capped ({})",
                                                format_bytes(*total_size)
                                            )),
                                    )
                                }),
                        )
                        .child(
                            Button::new("inspector-copy-text")
                                .ghost()
                                .xsmall()
                                .label("Copy")
                                .on_click(move |_, window, cx| {
                                    cb_copy(InspectorAction::CopyPreviewText, window, cx);
                                }),
                        ),
                )
                .child(
                    div()
                        .id("inspector-readonly-text-scroll")
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_scroll()
                        .bg(arc.canvas_bg)
                        .p(px(8.0))
                        .child(if lines.is_empty() {
                            div()
                                .text_size(px(11.0))
                                .text_color(palette.text_muted)
                                .child("(empty file)")
                                .into_any_element()
                        } else {
                            v_flex()
                                .gap(px(1.0))
                                .children(lines.into_iter().take(2500).enumerate().map(
                                    |(ix, line)| {
                                        h_flex()
                                            .items_start()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .w(px(line_num_w))
                                                    .flex_shrink_0()
                                                    .font_family(mono_font.clone())
                                                    .text_size(px(10.5))
                                                    .text_color(palette.text_muted)
                                                    .child(format!("{:>4}", ix + 1)),
                                            )
                                            .child(
                                                div()
                                                    .font_family(mono_font.clone())
                                                    .text_size(px(11.0))
                                                    .text_color(palette.text_primary)
                                                    .child(if line.is_empty() {
                                                        " ".to_string()
                                                    } else {
                                                        line.to_string()
                                                    }),
                                            )
                                    },
                                ))
                                .into_any_element()
                        }),
                )
                .into_any_element()
        }

        InspectorContent::Table {
            headers,
            rows,
            truncated,
            total_size,
        } => v_flex()
            .size_full()
            .child(
                h_flex()
                    .h(px(30.0))
                    .px(px(10.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(palette.hairline_subtle)
                    .bg(arc.canvas_bg)
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette.text_secondary)
                            .child(format!("{} cols · {} rows", headers.len(), rows.len())),
                    )
                    .when(*truncated, |row| {
                        row.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(palette.warning)
                                .child(format!("First rows of {}", format_bytes(*total_size))),
                        )
                    }),
            )
            .child(
                div()
                    .id("inspector-table-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .bg(arc.canvas_bg)
                    .child(
                        v_flex()
                            .min_w_full()
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .border_b_1()
                                    .border_color(palette.hairline)
                                    .bg(arc.canvas_surface)
                                    .children(headers.iter().map(|h| {
                                        div()
                                            .w(px(130.0))
                                            .flex_shrink_0()
                                            .px(px(8.0))
                                            .py(px(5.0))
                                            .text_size(px(10.5))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(palette.text_secondary)
                                            .truncate()
                                            .child(h.clone())
                                    })),
                            )
                            .children(rows.iter().enumerate().map(|(ri, row)| {
                                h_flex()
                                    .id(("insp-row", ri))
                                    .flex_shrink_0()
                                    .border_b_1()
                                    .border_color(palette.hairline_subtle)
                                    .when(ri % 2 == 1, |r| r.bg(palette.row_alt))
                                    .children(row.iter().map(|cell| {
                                        div()
                                            .w(px(130.0))
                                            .flex_shrink_0()
                                            .px(px(8.0))
                                            .py(px(4.5))
                                            .font_family(mono_font.clone())
                                            .text_size(px(10.5))
                                            .text_color(palette.text_primary)
                                            .truncate()
                                            .child(cell.clone())
                                    }))
                            })),
                    ),
            )
            .into_any_element(),

        InspectorContent::BinarySummary {
            content_type,
            size,
            etag,
            reason,
        } => {
            let cb_dl = on_action;
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .p(px(22.0))
                .gap(px(10.0))
                .child(
                    div()
                        .size(px(44.0))
                        .rounded(px(12.0))
                        .bg(palette.subtle_fill)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::Box)
                                .size(px(22.0))
                                .text_color(arc.space_accent),
                        ),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child(format_bytes(*size)),
                )
                .child(
                    div()
                        .font_family(mono_font)
                        .text_size(px(11.0))
                        .text_color(palette.text_secondary)
                        .child(content_type.clone()),
                )
                .when_some(etag.clone(), |col, tag| {
                    col.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette.text_muted)
                            .child(format!("ETag: {tag}")),
                    )
                })
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child(reason.clone()),
                )
                .child(
                    Button::new(SharedString::from("inspector-binary-download"))
                        .primary()
                        .small()
                        .label("Download to inspect")
                        .on_click(move |_, window, cx| {
                            cb_dl(InspectorAction::DownloadSelected, window, cx);
                        }),
                )
                .into_any_element()
        }
    }
}

fn render_metadata_body(
    state: &InspectorState,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    cx: &App,
    on_action: impl Fn(InspectorAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let mono_font = cx.theme().mono_font_family.clone();
    let Some((bucket, entry)) = state.selected.as_ref() else {
        return render_empty_inspector(palette);
    };

    let head_opt = match &state.head {
        AsyncLoadState::Loaded(h) => Some(h),
        _ => None,
    };

    let content_type = head_opt
        .and_then(|h| h.content_type.clone())
        .unwrap_or_else(|| "—".to_string());
    let size = format_bytes(
        head_opt
            .map(|h| h.content_length)
            .unwrap_or(entry.size_bytes),
    );
    let etag = head_opt
        .and_then(|h| h.etag.clone())
        .or_else(|| entry.etag.clone())
        .unwrap_or_else(|| "—".to_string());
    let modified = format_timestamp(
        head_opt
            .and_then(|h| h.last_modified)
            .or(entry.last_modified),
    );
    let storage_class = head_opt
        .and_then(|h| h.storage_class.clone())
        .or_else(|| entry.storage_class.clone())
        .unwrap_or_else(|| "STANDARD".to_string());

    let prop_row = |id_suffix: &'static str, label: &'static str, value: String| {
        let copy_val = value.clone();
        let copy_label = label.to_string();
        let cb_c = on_action.clone();
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .py(px(2.5))
            .child(
                div()
                    .w(px(92.0))
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(palette.text_muted)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(mono_font.clone())
                    .text_size(px(10.5))
                    .text_color(palette.text_primary)
                    .truncate()
                    .child(value),
            )
            .child(
                div()
                    .id(SharedString::from(format!("insp-copy-{id_suffix}")))
                    .size(px(20.0))
                    .flex_shrink_0()
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(palette.subtle_hover))
                    .on_click(move |_, window, cx| {
                        cb_c(
                            InspectorAction::CopyText {
                                label: copy_label.clone(),
                                value: copy_val.clone(),
                            },
                            window,
                            cx,
                        );
                    })
                    .child(
                        Icon::new(IconName::Copy)
                            .size(px(10.5))
                            .text_color(palette.text_muted),
                    ),
            )
    };

    let section_heading = |title: &'static str| {
        div()
            .text_size(px(10.0))
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(palette.text_muted)
            .child(title)
    };

    let cb_refresh = on_action.clone();
    let cb_copy_presign = on_action.clone();

    div()
        .id("inspector-metadata-scroll")
        .size_full()
        .overflow_y_scroll()
        .p(px(12.0))
        .child(
            v_flex()
                .w_full()
                .gap(px(14.0))
                // Core Properties
                .child(
                    v_flex()
                        .gap(px(4.0))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .child(section_heading("PROPERTIES"))
                                .child(
                                    div()
                                        .id("insp-refresh-meta")
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            cb_refresh(
                                                InspectorAction::RefreshMetadata,
                                                window,
                                                cx,
                                            );
                                        })
                                        .child(
                                            Icon::new(IconName::RefreshCw)
                                                .size(px(11.0))
                                                .text_color(palette.text_muted),
                                        ),
                                ),
                        )
                        .child(prop_row("bucket", "Bucket", bucket.clone()))
                        .child(prop_row("key", "Key", entry.key.clone()))
                        .child(prop_row("ctype", "Content-Type", content_type))
                        .child(prop_row("size", "Size", size))
                        .child(prop_row("etag", "ETag", etag))
                        .child(prop_row("mod", "Last-Modified", modified))
                        .child(prop_row("class", "Storage Class", storage_class)),
                )
                // Presigned URL Quick Strip
                .child(
                    v_flex()
                        .gap(px(6.0))
                        .pt(px(10.0))
                        .border_t_1()
                        .border_color(palette.hairline_subtle)
                        .child(section_heading("PRESIGNED GET URL"))
                        .child(
                            h_flex()
                                .gap(px(5.0))
                                .children(PresignTtl::PRESETS.into_iter().map(|ttl| {
                                    let active = state.quick_presign_ttl == Some(ttl);
                                    let cb_p = on_action.clone();
                                    div()
                                        .id(SharedString::from(format!(
                                            "insp-presign-{}",
                                            ttl.short_label()
                                        )))
                                        .flex_1()
                                        .h(px(26.0))
                                        .rounded(px(6.0))
                                        .border_1()
                                        .border_color(if active {
                                            arc.space_accent
                                        } else {
                                            palette.hairline
                                        })
                                        .bg(if active {
                                            arc.space_accent_soft
                                        } else {
                                            palette.subtle_fill
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .font_weight(if active {
                                            gpui_kit::FontWeight::SEMIBOLD
                                        } else {
                                            gpui_kit::FontWeight::MEDIUM
                                        })
                                        .text_color(if active {
                                            arc.space_accent
                                        } else {
                                            palette.text_secondary
                                        })
                                        .on_click(move |_, window, cx| {
                                            cb_p(InspectorAction::QuickPresign(ttl), window, cx);
                                        })
                                        .child(ttl.short_label())
                                })),
                        )
                        .when(state.quick_presign_loading, |col| {
                            col.child(
                                h_flex()
                                    .gap(px(6.0))
                                    .items_center()
                                    .child(Spinner::new().xsmall())
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(palette.text_muted)
                                            .child("Generating signed URL…"),
                                    ),
                            )
                        })
                        .when_some(state.quick_presign_error.clone(), |col, err| {
                            col.child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(palette.danger)
                                    .child(err),
                            )
                        })
                        .when_some(state.quick_presign_url.clone(), |col, url| {
                            let u_copy = url.clone();
                            col.child(
                                v_flex()
                                    .p(px(7.0))
                                    .gap(px(4.0))
                                    .rounded(px(6.0))
                                    .bg(palette.subtle_fill)
                                    .child(
                                        div()
                                            .font_family(mono_font.clone())
                                            .text_size(px(10.0))
                                            .text_color(palette.text_secondary)
                                            .truncate()
                                            .child(url),
                                    )
                                    .child(
                                        div()
                                            .id("insp-copy-presign-url")
                                            .cursor_pointer()
                                            .text_size(px(10.5))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(arc.space_accent)
                                            .on_click(move |_, window, cx| {
                                                cb_copy_presign(
                                                    InspectorAction::CopyText {
                                                        label: "Presigned URL".to_string(),
                                                        value: u_copy.clone(),
                                                    },
                                                    window,
                                                    cx,
                                                );
                                            })
                                            .child("Copied to clipboard · Click to copy again"),
                                    ),
                            )
                        }),
                )
                // Custom x-amz-meta-* metadata
                .child(
                    v_flex()
                        .gap(px(5.0))
                        .pt(px(10.0))
                        .border_t_1()
                        .border_color(palette.hairline_subtle)
                        .child(section_heading("USER METADATA (x-amz-meta-*)"))
                        .child(match &state.head {
                            AsyncLoadState::Idle | AsyncLoadState::Loading => h_flex()
                                .gap(px(6.0))
                                .items_center()
                                .child(Spinner::new().xsmall())
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(palette.text_muted)
                                        .child("Loading metadata…"),
                                )
                                .into_any_element(),
                            AsyncLoadState::Unavailable(msg) => div()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(msg.clone())
                                .into_any_element(),
                            AsyncLoadState::Loaded(head) if head.metadata.is_empty() => div()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child("No custom metadata headers.")
                                .into_any_element(),
                            AsyncLoadState::Loaded(head) => v_flex()
                                .gap(px(3.0))
                                .children(head.metadata.iter().map(|(k, v)| {
                                    h_flex()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .w(px(110.0))
                                                .flex_shrink_0()
                                                .font_family(mono_font.clone())
                                                .text_size(px(10.5))
                                                .text_color(palette.text_muted)
                                                .truncate()
                                                .child(k.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .font_family(mono_font.clone())
                                                .text_size(px(10.5))
                                                .text_color(palette.text_primary)
                                                .truncate()
                                                .child(v.clone()),
                                        )
                                }))
                                .into_any_element(),
                        }),
                )
                // Object Tags
                .child(
                    v_flex()
                        .gap(px(5.0))
                        .pt(px(10.0))
                        .border_t_1()
                        .border_color(palette.hairline_subtle)
                        .child(section_heading("OBJECT TAGS"))
                        .child(match &state.tags {
                            AsyncLoadState::Idle | AsyncLoadState::Loading => h_flex()
                                .gap(px(6.0))
                                .items_center()
                                .child(Spinner::new().xsmall())
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(palette.text_muted)
                                        .child("Loading tags…"),
                                )
                                .into_any_element(),
                            AsyncLoadState::Unavailable(msg) => div()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(msg.clone())
                                .into_any_element(),
                            AsyncLoadState::Loaded(tags) if tags.is_empty() => div()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child("No tags assigned.")
                                .into_any_element(),
                            AsyncLoadState::Loaded(tags) => h_flex()
                                .flex_wrap()
                                .gap(px(5.0))
                                .children(tags.iter().map(|t| {
                                    div()
                                        .px(px(7.0))
                                        .py(px(2.5))
                                        .rounded(px(5.0))
                                        .bg(palette.subtle_fill)
                                        .border_1()
                                        .border_color(palette.hairline_subtle)
                                        .font_family(mono_font.clone())
                                        .text_size(px(10.0))
                                        .text_color(palette.text_primary)
                                        .child(format!("{} = {}", t.key, t.value))
                                }))
                                .into_any_element(),
                        }),
                )
                // Object Versions
                .child(
                    v_flex()
                        .gap(px(6.0))
                        .pt(px(10.0))
                        .border_t_1()
                        .border_color(palette.hairline_subtle)
                        .child(section_heading("OBJECT VERSIONS"))
                        .child(match &state.versions {
                            AsyncLoadState::Idle | AsyncLoadState::Loading => h_flex()
                                .gap(px(6.0))
                                .items_center()
                                .child(Spinner::new().xsmall())
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(palette.text_muted)
                                        .child("Checking versions…"),
                                )
                                .into_any_element(),
                            AsyncLoadState::Unavailable(msg) => div()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(msg.clone())
                                .into_any_element(),
                            AsyncLoadState::Loaded(vers) if vers.is_empty() => div()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child("Versioning disabled or no versions found.")
                                .into_any_element(),
                            AsyncLoadState::Loaded(vers) => v_flex()
                                .gap(px(6.0))
                                .children(vers.iter().enumerate().map(|(ix, v)| {
                                    let vid_dl = v.version_id.clone();
                                    let sz_dl = v.size_bytes;
                                    let vid_restore = v.version_id.clone();
                                    let cb_dl = on_action.clone();
                                    let cb_res = on_action.clone();
                                    let short_id = if v.version_id.len() > 14 {
                                        format!("{}…", &v.version_id[..14])
                                    } else {
                                        v.version_id.clone()
                                    };

                                    v_flex()
                                        .p(px(8.0))
                                        .gap(px(5.0))
                                        .rounded(px(7.0))
                                        .bg(palette.subtle_fill)
                                        .border_1()
                                        .border_color(if v.is_latest {
                                            arc.space_accent.opacity(0.45)
                                        } else {
                                            palette.hairline_subtle
                                        })
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .font_family(mono_font.clone())
                                                        .text_size(px(10.5))
                                                        .text_color(palette.text_primary)
                                                        .truncate()
                                                        .child(short_id),
                                                )
                                                .child(
                                                    h_flex()
                                                        .gap(px(4.0))
                                                        .when(v.is_latest, |r| {
                                                            r.child(
                                                                div()
                                                                    .px(px(5.0))
                                                                    .py(px(1.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(arc.space_accent_soft)
                                                                    .text_size(px(9.5))
                                                                    .font_weight(
                                                                        gpui_kit::FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(arc.space_accent)
                                                                    .child("Latest"),
                                                            )
                                                        })
                                                        .when(v.is_delete_marker, |r| {
                                                            r.child(
                                                                div()
                                                                    .px(px(5.0))
                                                                    .py(px(1.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(palette.danger.opacity(0.15))
                                                                    .text_size(px(9.5))
                                                                    .font_weight(
                                                                        gpui_kit::FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(palette.danger)
                                                                    .child("Delete marker"),
                                                            )
                                                        }),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .text_size(px(10.0))
                                                .text_color(palette.text_muted)
                                                .child(if v.is_delete_marker {
                                                    "—".to_string()
                                                } else {
                                                    format_bytes(v.size_bytes)
                                                })
                                                .child(format_timestamp(v.last_modified)),
                                        )
                                        .when(!v.is_delete_marker, |card| {
                                            card.child(
                                                h_flex()
                                                    .gap(px(5.0))
                                                    .child(
                                                        Button::new(SharedString::from(format!(
                                                            "ver-dl-{ix}"
                                                        )))
                                                        .outline()
                                                        .xsmall()
                                                        .label("Download")
                                                        .on_click(move |_, window, cx| {
                                                            cb_dl(
                                                                InspectorAction::DownloadVersion {
                                                                    version_id: vid_dl.clone(),
                                                                    size_bytes: sz_dl,
                                                                },
                                                                window,
                                                                cx,
                                                            );
                                                        }),
                                                    )
                                                    .when(!v.is_latest, |r| {
                                                        r.child(
                                                            Button::new(SharedString::from(
                                                                format!("ver-restore-{ix}"),
                                                            ))
                                                            .ghost()
                                                            .xsmall()
                                                            .label("Restore")
                                                            .on_click(move |_, window, cx| {
                                                                cb_res(
                                                                    InspectorAction::RestoreVersion {
                                                                        version_id: vid_restore
                                                                            .clone(),
                                                                    },
                                                                    window,
                                                                    cx,
                                                                );
                                                            }),
                                                        )
                                                    }),
                                            )
                                        })
                                }))
                                .into_any_element(),
                        }),
                ),
        )
        .into_any_element()
}
