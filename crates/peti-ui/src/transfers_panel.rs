use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use peti_core::preview::format_bytes;
use peti_core::transfers::{TransferDirection, TransferItem, TransferStatus};
use studio_shell::theme::{ArcSpaceTheme, StudioPalette};

use crate::theme::format_speed;

#[derive(Debug, Clone)]
pub enum TransfersPanelAction {
    Close,
    ClearCompleted,
    Cancel(String),
    Retry(String),
}

pub fn render_transfers_panel(
    items: &[TransferItem],
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    on_action: impl Fn(TransfersPanelAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let active_count = items.iter().filter(|t| t.status.is_active()).count();
    let cb_clear = on_action.clone();
    let cb_close = on_action.clone();

    v_flex()
        .id("transfers-panel")
        .w_full()
        .h(px(196.0))
        .flex_shrink_0()
        .bg(arc.canvas_surface)
        .border_t_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .h(px(34.0))
                .px(px(12.0))
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(palette.hairline_subtle)
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::ArrowUpDown)
                                .size(px(13.5))
                                .text_color(arc.space_accent),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Transfers"),
                        )
                        .when(active_count > 0, |row| {
                            row.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(arc.space_accent_soft)
                                    .text_size(px(10.5))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(arc.space_accent)
                                    .child(format!("{active_count} active")),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Button::new("transfers-clear-completed")
                                .ghost()
                                .xsmall()
                                .label("Clear Completed")
                                .on_click(move |_, window, cx| {
                                    cb_clear(TransfersPanelAction::ClearCompleted, window, cx);
                                }),
                        )
                        .child(
                            div()
                                .id("transfers-close-btn")
                                .size(px(24.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(palette.subtle_hover))
                                .on_click(move |_, window, cx| {
                                    cb_close(TransfersPanelAction::Close, window, cx);
                                })
                                .child(
                                    Icon::new(IconName::X)
                                        .size(px(13.0))
                                        .text_color(palette.text_secondary),
                                ),
                        ),
                ),
        )
        .child(if items.is_empty() {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child("No active or recent transfers.")
                .into_any_element()
        } else {
            div()
                .id("transfers-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(10.0))
                .py(px(6.0))
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(5.0))
                        .children(items.iter().enumerate().map(|(ix, item)| {
                            render_transfer_row(ix, item, arc, palette, on_action.clone())
                        })),
                )
                .into_any_element()
        })
        .into_any_element()
}

fn render_transfer_row(
    ix: usize,
    item: &TransferItem,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    on_action: impl Fn(TransfersPanelAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let pct = item.percent();
    let dir_icon = match item.direction {
        TransferDirection::Upload => IconName::ArrowUp,
        TransferDirection::Download => IconName::ArrowDown,
    };
    let status_color = match item.status {
        TransferStatus::Completed => palette.success,
        TransferStatus::Failed => palette.danger,
        TransferStatus::Cancelled => palette.warning,
        TransferStatus::Queued | TransferStatus::Running => arc.space_accent,
    };
    let status_label = match item.status {
        TransferStatus::Queued => "Queued",
        TransferStatus::Running => "Running",
        TransferStatus::Completed => "Done",
        TransferStatus::Cancelled => "Cancelled",
        TransferStatus::Failed => "Failed",
    };

    let bytes_text = format!(
        "{} / {}",
        format_bytes(item.bytes_transferred),
        format_bytes(item.total_bytes)
    );
    let id_cancel = item.id.clone();
    let id_retry = item.id.clone();
    let cb_cancel = on_action.clone();
    let cb_retry = on_action;

    v_flex()
        .id(("transfer-row", ix))
        .w_full()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(7.0))
        .bg(arc.canvas_bg)
        .border_1()
        .border_color(palette.hairline_subtle)
        .gap(px(5.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(7.0))
                        .child(Icon::new(dir_icon).size(px(12.5)).text_color(status_color))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(format!("{}/{}", item.bucket, item.object_key)),
                        ),
                )
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(bytes_text),
                        )
                        .when(item.status == TransferStatus::Running, |row| {
                            row.child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(palette.text_secondary)
                                    .child(format_speed(item.speed_bps)),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(status_color)
                                .child(format!("{status_label} · {pct:.0}%")),
                        )
                        .when(item.status.is_active(), |row| {
                            row.child(
                                Button::new(SharedString::from(format!("transfer-cancel-{ix}")))
                                    .ghost()
                                    .xsmall()
                                    .label("Cancel")
                                    .on_click(move |_, window, cx| {
                                        cb_cancel(
                                            TransfersPanelAction::Cancel(id_cancel.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                            )
                        })
                        .when(
                            matches!(
                                item.status,
                                TransferStatus::Failed | TransferStatus::Cancelled
                            ),
                            |row| {
                                row.child(
                                    Button::new(SharedString::from(format!("transfer-retry-{ix}")))
                                        .outline()
                                        .xsmall()
                                        .label("Retry")
                                        .on_click(move |_, window, cx| {
                                            cb_retry(
                                                TransfersPanelAction::Retry(id_retry.clone()),
                                                window,
                                                cx,
                                            );
                                        }),
                                )
                            },
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(4.0))
                .rounded_full()
                .bg(palette.subtle_fill)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui_kit::relative(pct / 100.0))
                        .rounded_full()
                        .bg(status_color),
                ),
        )
        .when_some(item.error_message.as_ref(), |col, err| {
            col.child(
                div()
                    .text_size(px(10.5))
                    .text_color(palette.danger)
                    .truncate()
                    .child(err.clone()),
            )
        })
        .into_any_element()
}
