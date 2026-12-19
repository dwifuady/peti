use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use peti_core::s3::PresignTtl;
use studio_shell::modal::render_modal_backdrop;
use studio_shell::theme::{ArcSpaceTheme, StudioPalette};

pub struct PresignModalState {
    pub bucket: String,
    pub key: String,
    #[allow(dead_code)]
    pub display_name: String,
    pub ttl: PresignTtl,
    pub generated_url: Option<String>,
    pub is_loading: bool,
    pub error: Option<String>,
    pub copied: bool,
}

impl PresignModalState {
    pub fn new(bucket: String, key: String, display_name: String, ttl: PresignTtl) -> Self {
        Self {
            bucket,
            key,
            display_name,
            ttl,
            generated_url: None,
            is_loading: true,
            error: None,
            copied: false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum PresignModalAction {
    Dismiss,
    SelectTtl(PresignTtl),
    CopyUrl,
    CopyHttpsUrl,
}

pub fn render_presign_modal(
    state: &PresignModalState,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    cx: &App,
    on_action: impl Fn(PresignModalAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let mono_font = cx.theme().mono_font_family.clone();
    let cb_dismiss = on_action.clone();
    let cb_close = on_action.clone();
    let cb_copy = on_action.clone();
    let cb_https = on_action.clone();

    let card = v_flex()
        .id("presign-modal-card")
        .w(px(540.0))
        .p(px(18.0))
        .gap(px(14.0))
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
                            Icon::new(IconName::Link)
                                .size(px(15.0))
                                .text_color(arc.space_accent),
                        )
                        .child(
                            div()
                                .text_size(px(14.5))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Generate Presigned URL"),
                        ),
                )
                .child(
                    div()
                        .id("presign-close-x")
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.subtle_hover))
                        .on_click(move |_, window, cx| {
                            cb_close(PresignModalAction::Dismiss, window, cx);
                        })
                        .child(
                            Icon::new(IconName::X)
                                .size(px(13.0))
                                .text_color(palette.text_secondary),
                        ),
                ),
        )
        .child(
            div()
                .font_family(mono_font.clone())
                .text_size(px(11.0))
                .text_color(palette.text_secondary)
                .truncate()
                .child(format!("s3://{}/{}", state.bucket, state.key)),
        )
        .child(
            v_flex()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .child("Expiration"),
                )
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .children(PresignTtl::PRESETS.into_iter().map(|preset| {
                            let active = state.ttl == preset;
                            let cb_ttl = on_action.clone();
                            div()
                                .id(SharedString::from(format!(
                                    "presign-ttl-{}",
                                    preset.short_label()
                                )))
                                .px(px(12.0))
                                .py(px(5.0))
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
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .font_weight(if active {
                                    gpui_kit::FontWeight::SEMIBOLD
                                } else {
                                    gpui_kit::FontWeight::NORMAL
                                })
                                .text_color(if active {
                                    arc.space_accent
                                } else {
                                    palette.text_secondary
                                })
                                .on_click(move |_, window, cx| {
                                    cb_ttl(PresignModalAction::SelectTtl(preset), window, cx);
                                })
                                .child(preset.label())
                        })),
                ),
        )
        .child(
            v_flex()
                .min_h(px(68.0))
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(palette.subtle_fill)
                .border_1()
                .border_color(palette.hairline_subtle)
                .justify_center()
                .child(if state.is_loading {
                    h_flex()
                        .gap(px(8.0))
                        .items_center()
                        .justify_center()
                        .child(Spinner::new().xsmall())
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette.text_muted)
                                .child("Signing GET URL…"),
                        )
                        .into_any_element()
                } else if let Some(err) = &state.error {
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.danger)
                        .child(err.clone())
                        .into_any_element()
                } else if let Some(url) = &state.generated_url {
                    div()
                        .font_family(mono_font)
                        .text_size(px(10.5))
                        .text_color(palette.text_primary)
                        .child(url.clone())
                        .into_any_element()
                } else {
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child("Select an expiration duration above.")
                        .into_any_element()
                }),
        )
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(8.0))
                .child(
                    Button::new("presign-copy-https")
                        .ghost()
                        .small()
                        .label("Copy HTTPS URL")
                        .on_click(move |_, window, cx| {
                            cb_https(PresignModalAction::CopyHttpsUrl, window, cx);
                        }),
                )
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .child(
                            Button::new("presign-done-btn")
                                .outline()
                                .small()
                                .label("Close")
                                .on_click(move |_, window, cx| {
                                    cb_dismiss(PresignModalAction::Dismiss, window, cx);
                                }),
                        )
                        .child(
                            Button::new("presign-copy-btn")
                                .primary()
                                .small()
                                .disabled(state.generated_url.is_none() || state.is_loading)
                                .label(if state.copied { "Copied!" } else { "Copy URL" })
                                .on_click(move |_, window, cx| {
                                    cb_copy(PresignModalAction::CopyUrl, window, cx);
                                }),
                        ),
                ),
        );

    let cb_bg = on_action;
    render_modal_backdrop(
        "presign-modal-backdrop",
        "presign-modal-enter",
        card,
        move |_, window, cx| {
            cb_bg(PresignModalAction::Dismiss, window, cx);
        },
    )
}
