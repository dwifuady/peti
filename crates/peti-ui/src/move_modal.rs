use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Entity, InteractiveElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use studio_shell::modal::render_modal_backdrop;
use studio_shell::theme::{ArcSpaceTheme, StudioPalette};

pub struct MoveModalState {
    pub src_bucket: String,
    pub src_key: String,
    pub display_name: String,
    pub dst_bucket_input: Entity<InputState>,
    pub dst_key_input: Entity<InputState>,
    /// `(label, bucket, prefix)` quick targets from other open tabs.
    pub quick_destinations: Vec<(String, String, String)>,
    pub error: Option<String>,
    pub is_running: bool,
}

impl MoveModalState {
    pub fn new(
        src_bucket: String,
        src_key: String,
        display_name: String,
        quick_destinations: Vec<(String, String, String)>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let b_init = src_bucket.clone();
        let k_init = src_key.clone();
        let dst_bucket_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("destination-bucket")
                .default_value(b_init)
        });
        let dst_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("path/to/object")
                .default_value(k_init)
        });
        dst_key_input.update(cx, |s, cx| s.focus(window, cx));
        Self {
            src_bucket,
            src_key,
            display_name,
            dst_bucket_input,
            dst_key_input,
            quick_destinations,
            error: None,
            is_running: false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum MoveModalAction {
    Dismiss,
    ApplyDestination(String, String),
    Submit,
}

pub fn render_move_modal(
    state: &MoveModalState,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    cx: &App,
    on_action: impl Fn(MoveModalAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let mono_font = cx.theme().mono_font_family.clone();
    let cb_dismiss = on_action.clone();
    let cb_cancel = on_action.clone();
    let cb_submit = on_action.clone();
    let cb_bg = on_action.clone();

    let card = v_flex()
        .id("move-modal-card")
        .w(px(500.0))
        .p(px(18.0))
        .gap(px(12.0))
        .rounded(px(12.0))
        .bg(palette.modal_bg)
        .border_1()
        .border_color(palette.card_border)
        .shadow_lg()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::ArrowRight)
                                .size(px(15.0))
                                .text_color(arc.space_accent),
                        )
                        .child(
                            div()
                                .text_size(px(14.5))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Rename / Move Object"),
                        ),
                )
                .child(
                    div()
                        .id("move-close-x")
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.subtle_hover))
                        .on_click(move |_, window, cx| {
                            cb_dismiss(MoveModalAction::Dismiss, window, cx);
                        })
                        .child(
                            Icon::new(IconName::X)
                                .size(px(13.0))
                                .text_color(palette.text_secondary),
                        ),
                ),
        )
        .child(
            v_flex()
                .gap(px(3.0))
                .p(px(9.0))
                .rounded(px(7.0))
                .bg(palette.subtle_fill)
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(palette.text_muted)
                        .child("SOURCE"),
                )
                .child(
                    div()
                        .font_family(mono_font)
                        .text_size(px(11.0))
                        .text_color(palette.text_secondary)
                        .truncate()
                        .child(format!("s3://{}/{}", state.src_bucket, state.src_key)),
                ),
        )
        .when(!state.quick_destinations.is_empty(), |col| {
            col.child(
                v_flex()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette.text_muted)
                            .child("Quick destinations (open tabs)"),
                    )
                    .child(h_flex().flex_wrap().gap(px(5.0)).children(
                        state.quick_destinations.iter().enumerate().map(
                            |(ix, (label, bucket, prefix))| {
                                let b = bucket.clone();
                                let k = format!("{}{}", prefix, state.display_name);
                                let cb_q = on_action.clone();
                                div()
                                    .id(SharedString::from(format!("move-quick-dst-{ix}")))
                                    .px(px(8.0))
                                    .py(px(3.5))
                                    .rounded(px(5.0))
                                    .bg(arc.space_accent_soft)
                                    .border_1()
                                    .border_color(arc.space_accent.opacity(0.4))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(arc.space_accent)
                                    .on_click(move |_, window, cx| {
                                        cb_q(
                                            MoveModalAction::ApplyDestination(b.clone(), k.clone()),
                                            window,
                                            cx,
                                        );
                                    })
                                    .child(label.clone())
                            },
                        ),
                    )),
            )
        })
        .child(
            v_flex()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_secondary)
                        .child("Destination bucket"),
                )
                .child(Input::new(&state.dst_bucket_input).small()),
        )
        .child(
            v_flex()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_secondary)
                        .child("Destination key"),
                )
                .child(Input::new(&state.dst_key_input).small()),
        )
        .when_some(state.error.clone(), |col, err| {
            col.child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.danger)
                    .child(err),
            )
        })
        .child(
            h_flex()
                .justify_end()
                .gap(px(8.0))
                .child(
                    Button::new("move-cancel-btn")
                        .outline()
                        .small()
                        .label("Cancel")
                        .on_click(move |_, window, cx| {
                            cb_cancel(MoveModalAction::Dismiss, window, cx);
                        }),
                )
                .child(
                    Button::new("move-submit-btn")
                        .primary()
                        .small()
                        .disabled(state.is_running)
                        .label(if state.is_running {
                            "Moving…"
                        } else {
                            "Move / Rename"
                        })
                        .on_click(move |_, window, cx| {
                            cb_submit(MoveModalAction::Submit, window, cx);
                        }),
                ),
        );

    render_modal_backdrop(
        "move-modal-backdrop",
        "move-modal-enter",
        card,
        move |_, window, cx| {
            cb_bg(MoveModalAction::Dismiss, window, cx);
        },
    )
}
