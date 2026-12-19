use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Entity, InteractiveElement as _, ParentElement as _,
    Styled as _, Window, div, px,
};
use peti_core::guardrails::ProtectedConfirmation;
use studio_shell::modal::render_modal_backdrop;
use studio_shell::theme::StudioPalette;

#[derive(Debug, Clone)]
pub enum PendingConfirmationKind {
    Delete {
        keys: Vec<String>,
    },
    OverwriteUpload {
        targets: Vec<(PathBuf, String)>,
        colliding_keys: Vec<String>,
    },
    Move {
        src_bucket: String,
        src_key: String,
        dst_bucket: String,
        dst_key: String,
    },
    RestoreVersion {
        bucket: String,
        key: String,
        version_id: String,
    },
}

pub struct ConfirmModalState {
    pub confirmation: ProtectedConfirmation,
    pub kind: PendingConfirmationKind,
    pub input: Entity<InputState>,
    pub error: Option<String>,
}

impl ConfirmModalState {
    pub fn new(
        confirmation: ProtectedConfirmation,
        kind: PendingConfirmationKind,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let placeholder = format!("Type \"{}\" to confirm", confirmation.expected_phrase());
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        if confirmation.requires_typed_confirmation {
            input.update(cx, |s, cx| s.focus(window, cx));
        }
        Self {
            confirmation,
            kind,
            input,
            error: None,
        }
    }

    pub fn summary_title(&self) -> String {
        match &self.kind {
            PendingConfirmationKind::Delete { keys } => format!("Delete {} object(s)?", keys.len()),
            PendingConfirmationKind::OverwriteUpload { colliding_keys, .. } => {
                format!("Overwrite {} existing object(s)?", colliding_keys.len())
            }
            PendingConfirmationKind::Move { .. } => "Move / Rename object?".to_string(),
            PendingConfirmationKind::RestoreVersion { .. } => "Restore object version?".to_string(),
        }
    }

    pub fn summary_lines(&self) -> Vec<String> {
        match &self.kind {
            PendingConfirmationKind::Delete { keys } => keys.iter().take(6).cloned().collect(),
            PendingConfirmationKind::OverwriteUpload { colliding_keys, .. } => {
                colliding_keys.iter().take(6).cloned().collect()
            }
            PendingConfirmationKind::Move {
                src_bucket,
                src_key,
                dst_bucket,
                dst_key,
            } => vec![
                format!("From: s3://{src_bucket}/{src_key}"),
                format!("To:   s3://{dst_bucket}/{dst_key}"),
            ],
            PendingConfirmationKind::RestoreVersion {
                bucket,
                key,
                version_id,
            } => vec![
                format!("Object:  s3://{bucket}/{key}"),
                format!("Version: {version_id}"),
                "This copies the selected version onto the current key as the new latest version."
                    .to_string(),
            ],
        }
    }

    pub fn confirm_label(&self) -> &'static str {
        match &self.kind {
            PendingConfirmationKind::Delete { .. } => "Delete",
            PendingConfirmationKind::OverwriteUpload { .. } => "Upload & Overwrite",
            PendingConfirmationKind::Move { .. } => "Move / Rename",
            PendingConfirmationKind::RestoreVersion { .. } => "Restore Version",
        }
    }

    pub fn is_danger(&self) -> bool {
        matches!(self.kind, PendingConfirmationKind::Delete { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmModalAction {
    Cancel,
    Confirm,
}

pub fn render_confirm_modal(
    state: &ConfirmModalState,
    palette: StudioPalette,
    cx: &App,
    on_action: impl Fn(ConfirmModalAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let mono_font = cx.theme().mono_font_family.clone();
    let requires_typed = state.confirmation.requires_typed_confirmation;
    let typed = state.input.read(cx).value().to_string();
    let can_confirm = state.confirmation.validate(&typed);
    let expected = state.confirmation.expected_phrase().to_string();

    let cb_cancel = on_action.clone();
    let cb_confirm = on_action.clone();
    let cb_backdrop = on_action;

    let total_extra = match &state.kind {
        PendingConfirmationKind::Delete { keys } if keys.len() > 6 => Some(keys.len() - 6),
        PendingConfirmationKind::OverwriteUpload { colliding_keys, .. }
            if colliding_keys.len() > 6 =>
        {
            Some(colliding_keys.len() - 6)
        }
        _ => None,
    };

    let card = v_flex()
        .id("confirm-modal-card")
        .w(px(460.0))
        .p(px(18.0))
        .gap(px(12.0))
        .rounded(px(12.0))
        .bg(palette.modal_bg)
        .border_1()
        .border_color(if requires_typed {
            palette.warning.opacity(0.7)
        } else {
            palette.card_border
        })
        .shadow_lg()
        .child(
            div()
                .text_size(px(14.5))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child(state.summary_title()),
        )
        .when(requires_typed, |col| {
            col.child(
                h_flex()
                    .p(px(10.0))
                    .rounded(px(7.0))
                    .bg(palette.warning.opacity(0.14))
                    .border_1()
                    .border_color(palette.warning)
                    .gap(px(8.0))
                    .items_start()
                    .child(
                        Icon::new(IconName::Shield)
                            .size(px(14.5))
                            .text_color(palette.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.5))
                            .text_color(palette.text_primary)
                            .child(format!(
                                "Protected Space — you are about to {} data in \"{}\". Type the exact Space name below to continue.",
                                state.confirmation.action.verb(),
                                expected
                            )),
                    ),
            )
        })
        .child(
            v_flex()
                .p(px(10.0))
                .rounded(px(7.0))
                .bg(palette.subtle_fill)
                .gap(px(3.0))
                .children(state.summary_lines().into_iter().map(|line| {
                    div()
                        .font_family(mono_font.clone())
                        .text_size(px(11.0))
                        .text_color(palette.text_secondary)
                        .truncate()
                        .child(line)
                }))
                .when_some(total_extra, |col, extra| {
                    col.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette.text_muted)
                            .child(format!("…and {extra} more")),
                    )
                }),
        )
        .when(requires_typed, |col| {
            col.child(
                v_flex()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text_secondary)
                            .child(format!("Confirm by typing \"{expected}\":")),
                    )
                    .child(Input::new(&state.input).small()),
            )
        })
        .when_some(state.error.clone(), |col, err| {
            col.child(div().text_size(px(11.0)).text_color(palette.danger).child(err))
        })
        .child(
            h_flex()
                .justify_end()
                .gap(px(8.0))
                .child(
                    Button::new("confirm-modal-cancel")
                        .outline()
                        .small()
                        .label("Cancel")
                        .on_click(move |_, window, cx| {
                            cb_cancel(ConfirmModalAction::Cancel, window, cx);
                        }),
                )
                .child(if state.is_danger() {
                    Button::new("confirm-modal-go")
                        .danger()
                        .small()
                        .disabled(!can_confirm)
                        .label(state.confirm_label())
                        .on_click(move |_, window, cx| {
                            cb_confirm(ConfirmModalAction::Confirm, window, cx);
                        })
                } else {
                    Button::new("confirm-modal-go")
                        .primary()
                        .small()
                        .disabled(!can_confirm)
                        .label(state.confirm_label())
                        .on_click(move |_, window, cx| {
                            cb_confirm(ConfirmModalAction::Confirm, window, cx);
                        })
                }),
        );

    render_modal_backdrop(
        "confirm-modal-backdrop",
        "confirm-modal-enter",
        card,
        move |_, window, cx| {
            cb_backdrop(ConfirmModalAction::Cancel, window, cx);
        },
    )
}
