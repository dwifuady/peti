use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px, rgb,
};
use peti_core::auth::paste::{ParsedTempCredentials, parse_pasted_credentials};
use peti_core::auth::presets::PROVIDER_PRESETS;
use peti_core::auth::profile::{DiscoveredProfile, RefreshCommandOutput, discover_aws_profiles};
use peti_core::auth::sso::{DeviceAuthStart, SsoAccount, SsoAccountRole};
use peti_core::auth::{AuthConfig, AuthMode, mask_access_key};
use peti_core::storage::Space;
use studio_core::{DEFAULT_SPACE_COLOR, SPACE_COLORS};
use studio_shell::modal::render_modal_backdrop;
use studio_shell::rail::WORKSPACE_ICONS;
use studio_shell::theme::{ArcSpaceTheme, StudioPalette, parse_hex_color};

pub enum SsoFlowStatus {
    Idle,
    Starting,
    Polling {
        start: DeviceAuthStart,
        cancel: Arc<AtomicBool>,
    },
    Authenticated {
        access_token: String,
        accounts: Vec<SsoAccount>,
        roles: Vec<SsoAccountRole>,
        loading_roles: bool,
    },
    Failed(String),
}

pub struct SpaceModalState {
    pub editing_space_id: Option<String>,
    pub name_input: Entity<InputState>,
    pub color: String,
    pub icon: String,
    pub is_protected: bool,
    pub auth_mode: AuthMode,

    // AWS SSO
    pub sso_start_url_input: Entity<InputState>,
    pub sso_region_input: Entity<InputState>,
    pub sso_target_region_input: Entity<InputState>,
    pub sso_selected_account_id: String,
    pub sso_selected_account_name: String,
    pub sso_selected_role_name: String,
    pub sso_flow: SsoFlowStatus,

    // AWS CLI Profile
    pub discovered_profiles: Vec<DiscoveredProfile>,
    pub profile_name_input: Entity<InputState>,
    pub profile_region_input: Entity<InputState>,
    pub profile_refresh_cmd_input: Entity<InputState>,
    pub refresh_running: bool,
    pub refresh_output: Option<Result<RefreshCommandOutput, String>>,

    // Quick-Paste Temp Creds
    pub paste_input: Entity<TextareaState>,
    pub paste_region_input: Entity<InputState>,
    pub paste_endpoint_input: Entity<InputState>,
    pub paste_force_path_style: bool,
    pub parsed_temp: Option<Result<ParsedTempCredentials, String>>,

    // Static Key / S3-Compatible
    pub static_preset: Option<String>,
    pub static_access_key_input: Entity<InputState>,
    pub static_secret_key_input: Entity<InputState>,
    pub static_region_input: Entity<InputState>,
    pub static_endpoint_input: Entity<InputState>,
    pub static_force_path_style: bool,
    pub has_existing_secret: bool,

    pub error: Option<String>,
}

impl SpaceModalState {
    pub fn new(
        existing: Option<&Space>,
        initial_mode: Option<AuthMode>,
        has_existing_secret: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let name_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("e.g. Production S3");
            if let Some(sp) = existing {
                s.set_value(sp.name.clone(), window, cx);
            }
            s
        });
        let color = existing
            .map(|s| s.color.clone())
            .unwrap_or_else(|| DEFAULT_SPACE_COLOR.to_string());
        let icon = existing
            .and_then(|s| s.icon.clone())
            .unwrap_or_else(|| "cloud".to_string());
        let is_protected = existing.is_some_and(|s| s.is_protected);
        let auth_mode = initial_mode
            .or_else(|| existing.map(|s| s.auth_mode))
            .unwrap_or(AuthMode::AwsSso);

        let discovered_profiles = discover_aws_profiles();

        let (
            sso_start,
            sso_region,
            sso_target_region,
            sso_acc_id,
            sso_acc_name,
            sso_role,
            prof_name,
            prof_region,
            prof_cmd,
            paste_region,
            paste_endpoint,
            paste_path_style,
            static_preset,
            static_ak,
            static_region,
            static_ep,
            static_path_style,
        ) = match existing.map(|s| &s.auth_config) {
            Some(AuthConfig::AwsSso {
                start_url,
                sso_region,
                account_id,
                account_name,
                role_name,
                region,
            }) => (
                start_url.clone(),
                sso_region.clone(),
                region.clone(),
                account_id.clone(),
                account_name.clone(),
                role_name.clone(),
                String::new(),
                String::new(),
                String::new(),
                "us-east-1".to_string(),
                String::new(),
                false,
                Some("aws_s3".to_string()),
                String::new(),
                "us-east-1".to_string(),
                String::new(),
                false,
            ),
            Some(AuthConfig::AwsProfile {
                profile_name,
                region_override,
                refresh_command,
            }) => (
                String::new(),
                "us-east-1".to_string(),
                "us-east-1".to_string(),
                String::new(),
                String::new(),
                String::new(),
                profile_name.clone(),
                region_override.clone().unwrap_or_default(),
                refresh_command.clone().unwrap_or_default(),
                "us-east-1".to_string(),
                String::new(),
                false,
                Some("aws_s3".to_string()),
                String::new(),
                "us-east-1".to_string(),
                String::new(),
                false,
            ),
            Some(AuthConfig::TempCredentials {
                region,
                endpoint_url,
                force_path_style,
            }) => (
                String::new(),
                "us-east-1".to_string(),
                "us-east-1".to_string(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                region.clone(),
                endpoint_url.clone().unwrap_or_default(),
                *force_path_style,
                Some("aws_s3".to_string()),
                String::new(),
                "us-east-1".to_string(),
                String::new(),
                false,
            ),
            Some(AuthConfig::StaticKey {
                access_key_id,
                region,
                endpoint_url,
                force_path_style,
                provider_preset,
            }) => (
                String::new(),
                "us-east-1".to_string(),
                "us-east-1".to_string(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                "us-east-1".to_string(),
                String::new(),
                false,
                provider_preset.clone(),
                access_key_id.clone(),
                region.clone(),
                endpoint_url.clone().unwrap_or_default(),
                *force_path_style,
            ),
            None => (
                String::new(),
                "us-east-1".to_string(),
                "us-east-1".to_string(),
                String::new(),
                String::new(),
                String::new(),
                discovered_profiles
                    .first()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "default".to_string()),
                String::new(),
                String::new(),
                "us-east-1".to_string(),
                String::new(),
                false,
                Some("aws_s3".to_string()),
                String::new(),
                "us-east-1".to_string(),
                String::new(),
                false,
            ),
        };

        let sso_start_url_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("https://my-org.awsapps.com/start");
            s.set_value(sso_start, window, cx);
            s
        });
        let sso_region_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("us-east-1");
            s.set_value(sso_region, window, cx);
            s
        });
        let sso_target_region_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("us-east-1");
            s.set_value(sso_target_region, window, cx);
            s
        });

        let profile_name_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("default");
            s.set_value(prof_name, window, cx);
            s
        });
        let profile_region_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Optional region override");
            s.set_value(prof_region, window, cx);
            s
        });
        let profile_refresh_cmd_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx)
                .placeholder("Optional: e.g. saml2aws login --profile dev");
            s.set_value(prof_cmd, window, cx);
            s
        });

        let paste_input = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(
                "Paste export AWS_ACCESS_KEY_ID=..., $env:AWS_ACCESS_KEY_ID=..., set ..., or INI credentials",
            )
        });
        let paste_region_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("us-east-1");
            s.set_value(paste_region, window, cx);
            s
        });
        let paste_endpoint_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Optional custom S3 endpoint URL");
            s.set_value(paste_endpoint, window, cx);
            s
        });

        let static_access_key_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("AKIA...");
            s.set_value(static_ak, window, cx);
            s
        });
        let static_secret_key_input = cx.new(|cx| {
            let placeholder = if has_existing_secret {
                "Leave blank to keep stored secret key"
            } else {
                "Stored securely in Windows Credential Manager"
            };
            InputState::new(window, cx)
                .placeholder(placeholder)
                .masked(true)
        });
        let static_region_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("us-east-1");
            s.set_value(static_region, window, cx);
            s
        });
        let static_endpoint_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Optional custom S3 endpoint URL");
            s.set_value(static_ep, window, cx);
            s
        });

        Self {
            editing_space_id: existing.map(|s| s.id.clone()),
            name_input,
            color,
            icon,
            is_protected,
            auth_mode,
            sso_start_url_input,
            sso_region_input,
            sso_target_region_input,
            sso_selected_account_id: sso_acc_id,
            sso_selected_account_name: sso_acc_name,
            sso_selected_role_name: sso_role,
            sso_flow: SsoFlowStatus::Idle,
            discovered_profiles,
            profile_name_input,
            profile_region_input,
            profile_refresh_cmd_input,
            refresh_running: false,
            refresh_output: None,
            paste_input,
            paste_region_input,
            paste_endpoint_input,
            paste_force_path_style: paste_path_style,
            parsed_temp: None,
            static_preset,
            static_access_key_input,
            static_secret_key_input,
            static_region_input,
            static_endpoint_input,
            static_force_path_style: static_path_style,
            has_existing_secret,
            error: None,
        }
    }

    pub fn cancel_sso_if_polling(&self) {
        if let SsoFlowStatus::Polling { cancel, .. } = &self.sso_flow {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn refresh_parsed_paste(&mut self, window: &mut Window, cx: &mut App) {
        let raw = self.paste_input.read(cx).value().to_string();
        if raw.trim().is_empty() {
            self.parsed_temp = None;
            return;
        }
        match parse_pasted_credentials(&raw) {
            Ok(creds) => {
                if let Some(reg) = &creds.region {
                    self.paste_region_input
                        .update(cx, |s, cx| s.set_value(reg.clone(), window, cx));
                }
                self.parsed_temp = Some(Ok(creds));
            }
            Err(e) => {
                self.parsed_temp = Some(Err(e.to_string()));
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum SpaceModalAction {
    Dismiss,
    Save,
    Delete,
    SelectColor(String),
    SelectIcon(String),
    ToggleProtected,
    SelectAuthMode(AuthMode),
    StartSsoSignIn,
    CancelSsoSignIn,
    OpenSsoUrl(String),
    SelectSsoAccount(String, String),
    SelectSsoRole(String),
    SelectProfile(String),
    RunRefreshCommand,
    TogglePastePathStyle,
    ParsePasteNow,
    ApplyPreset(&'static str),
    ToggleStaticPathStyle,
}

pub fn render_space_modal<V: 'static>(
    modal: &SpaceModalState,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    cx: &mut Context<V>,
    on_action: impl Fn(&mut V, SpaceModalAction, &mut Window, &mut Context<V>) + Clone + 'static,
) -> AnyElement {
    let mono_font = cx.theme().mono_font_family.clone();
    let title = if modal.editing_space_id.is_some() {
        "Edit Space"
    } else {
        "New Space"
    };
    let is_editing = modal.editing_space_id.is_some();

    let cb_dismiss = on_action.clone();
    let cb_close = on_action.clone();
    let cb_cancel = on_action.clone();
    let cb_save = on_action.clone();
    let cb_delete = on_action.clone();
    let cb_protected = on_action.clone();

    let card = v_flex()
        .id("space-modal-card")
        .w(px(640.0))
        .max_h(px(720.0))
        .rounded(px(12.0))
        .bg(palette.modal_bg)
        .border_1()
        .border_color(palette.card_border)
        .shadow_lg()
        .overflow_hidden()
        // Header
        .child(
            h_flex()
                .h(px(46.0))
                .px(px(18.0))
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(palette.hairline)
                .child(
                    div()
                        .text_size(px(14.5))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child(title),
                )
                .child(
                    div()
                        .id("space-modal-close")
                        .size(px(26.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.subtle_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cb_close(this, SpaceModalAction::Dismiss, window, cx);
                        }))
                        .child(
                            Icon::new(IconName::X)
                                .size(px(14.0))
                                .text_color(palette.text_secondary),
                        ),
                ),
        )
        // Body
        .child(
            div()
                .id("space-modal-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(18.0))
                .py(px(14.0))
                .child(
                    v_flex()
                        .gap(px(12.0))
                        // Name & Protected
                        .child(
                            h_flex()
                                .w_full()
                                .items_end()
                                .gap(px(12.0))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(5.0))
                                        .child(field_label("Space Name", palette))
                                        .child(Input::new(&modal.name_input).small()),
                                )
                                .child(
                                    h_flex()
                                        .id("space-protected-toggle")
                                        .h(px(30.0))
                                        .px(px(10.0))
                                        .rounded(px(7.0))
                                        .border_1()
                                        .cursor_pointer()
                                        .items_center()
                                        .gap(px(6.0))
                                        .when(modal.is_protected, |d| {
                                            d.bg(palette.warning.opacity(0.14))
                                                .border_color(palette.warning)
                                                .text_color(palette.warning)
                                        })
                                        .when(!modal.is_protected, |d| {
                                            d.bg(palette.card_bg)
                                                .border_color(palette.card_border)
                                                .text_color(palette.text_secondary)
                                                .hover(|s| s.bg(palette.subtle_hover))
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cb_protected(
                                                this,
                                                SpaceModalAction::ToggleProtected,
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child(Icon::new(IconName::Shield).size(px(13.0)))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .child(if modal.is_protected {
                                                    "Protected"
                                                } else {
                                                    "Writable"
                                                }),
                                        ),
                                ),
                        )
                        // Color swatches
                        .child(
                            v_flex()
                                .gap(px(5.0))
                                .child(field_label("Accent Color", palette))
                                .child(h_flex().flex_wrap().gap(px(6.0)).children(
                                    SPACE_COLORS.iter().map(|&(name, hex)| {
                                        let active = modal.color.eq_ignore_ascii_case(hex);
                                        let swatch_color = parse_hex_color(hex);
                                        let hex_owned = hex.to_string();
                                        let cb = on_action.clone();
                                        div()
                                            .id(SharedString::from(format!("swatch-{name}")))
                                            .size(px(22.0))
                                            .rounded_full()
                                            .cursor_pointer()
                                            .bg(swatch_color)
                                            .when(active, |d| {
                                                d.border_2().border_color(palette.text_primary)
                                            })
                                            .when(!active, |d| {
                                                d.border_1().border_color(palette.card_border)
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cb(
                                                    this,
                                                    SpaceModalAction::SelectColor(
                                                        hex_owned.clone(),
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                    }),
                                )),
                        )
                        // Icon picker
                        .child(
                            v_flex()
                                .gap(px(5.0))
                                .child(field_label("Icon", palette))
                                .child(h_flex().flex_wrap().gap(px(4.0)).children(
                                    WORKSPACE_ICONS.iter().take(12).map(|&(id, _label, icon)| {
                                        let active = modal.icon.eq_ignore_ascii_case(id);
                                        let id_owned = id.to_string();
                                        let cb = on_action.clone();
                                        div()
                                            .id(SharedString::from(format!("icon-pick-{id}")))
                                            .size(px(28.0))
                                            .rounded(px(7.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .border_1()
                                            .when(active, |d| {
                                                d.bg(arc.space_accent_soft)
                                                    .border_color(arc.space_accent)
                                                    .text_color(arc.space_accent)
                                            })
                                            .when(!active, |d| {
                                                d.bg(palette.card_bg)
                                                    .border_color(palette.card_border)
                                                    .text_color(palette.text_secondary)
                                                    .hover(|s| s.bg(palette.subtle_hover))
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cb(
                                                    this,
                                                    SpaceModalAction::SelectIcon(id_owned.clone()),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(Icon::new(icon).size(px(14.0)))
                                    }),
                                )),
                        )
                        // Auth Mode tabs
                        .child(
                            v_flex()
                                .gap(px(8.0))
                                .child(field_label("Authentication Mode", palette))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .p(px(3.0))
                                        .rounded(px(8.0))
                                        .bg(palette.subtle_fill)
                                        .gap(px(3.0))
                                        .children(
                                            [
                                                AuthMode::AwsSso,
                                                AuthMode::AwsProfile,
                                                AuthMode::TempCredentials,
                                                AuthMode::StaticKey,
                                            ]
                                            .into_iter()
                                            .map(
                                                |mode| {
                                                    let active = modal.auth_mode == mode;
                                                    let cb = on_action.clone();
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "auth-tab-{}",
                                                            mode.as_str()
                                                        )))
                                                        .flex_1()
                                                        .h(px(28.0))
                                                        .rounded(px(6.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .text_size(px(11.5))
                                                        .when(active, |d| {
                                                            d.bg(palette.modal_bg)
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(palette.text_primary)
                                                                .shadow_sm()
                                                        })
                                                        .when(!active, |d| {
                                                            d.text_color(palette.text_secondary)
                                                                .hover(|s| {
                                                                    s.bg(palette.subtle_hover)
                                                                })
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                cb(
                                                                this,
                                                                SpaceModalAction::SelectAuthMode(
                                                                    mode,
                                                                ),
                                                                window,
                                                                cx,
                                                            );
                                                            },
                                                        ))
                                                        .child(mode.label())
                                                },
                                            ),
                                        ),
                                ),
                        )
                        // Active auth mode form
                        .child(render_auth_mode_section(
                            modal,
                            arc,
                            palette,
                            mono_font.clone(),
                            cx,
                            on_action,
                        ))
                        // Inline error
                        .when_some(modal.error.as_ref(), |col, err| {
                            col.child(
                                h_flex()
                                    .p(px(10.0))
                                    .rounded(px(7.0))
                                    .bg(palette.danger.opacity(0.14))
                                    .border_1()
                                    .border_color(palette.danger)
                                    .gap(px(8.0))
                                    .items_center()
                                    .child(
                                        Icon::new(IconName::CircleAlert)
                                            .size(px(14.0))
                                            .text_color(palette.danger),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_size(px(11.5))
                                            .text_color(palette.danger)
                                            .child(err.clone()),
                                    ),
                            )
                        }),
                ),
        )
        // Footer
        .child(
            h_flex()
                .h(px(52.0))
                .px(px(18.0))
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .border_t_1()
                .border_color(palette.hairline)
                .child(div().when(is_editing, |d| {
                    d.child(
                        Button::new("space-modal-delete")
                            .danger()
                            .small()
                            .label("Delete Space")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cb_delete(this, SpaceModalAction::Delete, window, cx);
                            })),
                    )
                }))
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .child(
                            Button::new("space-modal-cancel")
                                .outline()
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cb_cancel(this, SpaceModalAction::Dismiss, window, cx);
                                })),
                        )
                        .child(
                            Button::new("space-modal-save")
                                .primary()
                                .small()
                                .label("Save Space")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cb_save(this, SpaceModalAction::Save, window, cx);
                                })),
                        ),
                ),
        );

    render_modal_backdrop(
        "space-modal-backdrop",
        "space-modal-enter",
        card,
        cx.listener(move |this, _, window, cx| {
            cb_dismiss(this, SpaceModalAction::Dismiss, window, cx);
        }),
    )
}

fn render_auth_mode_section<V: 'static>(
    modal: &SpaceModalState,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    mono_font: SharedString,
    cx: &mut Context<V>,
    on_action: impl Fn(&mut V, SpaceModalAction, &mut Window, &mut Context<V>) + Clone + 'static,
) -> AnyElement {
    let card = v_flex()
        .w_full()
        .p(px(12.0))
        .gap(px(10.0))
        .rounded(px(8.0))
        .bg(palette.card_bg)
        .border_1()
        .border_color(palette.card_border);

    match modal.auth_mode {
        AuthMode::AwsSso => {
            let cb_start = on_action.clone();
            let cb_cancel = on_action.clone();
            card.child(
                h_flex()
                    .gap(px(10.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(4.0))
                            .child(field_label("SSO Start URL", palette))
                            .child(Input::new(&modal.sso_start_url_input).small()),
                    )
                    .child(
                        v_flex()
                            .w(px(130.0))
                            .gap(px(4.0))
                            .child(field_label("SSO Region", palette))
                            .child(Input::new(&modal.sso_region_input).small()),
                    ),
            )
            .child(
                h_flex()
                    .items_end()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        v_flex()
                            .w(px(160.0))
                            .gap(px(4.0))
                            .child(field_label("Default S3 Region", palette))
                            .child(Input::new(&modal.sso_target_region_input).small()),
                    )
                    .child(match &modal.sso_flow {
                        SsoFlowStatus::Polling { .. } => Button::new("sso-cancel-btn")
                            .outline()
                            .small()
                            .label("Cancel Sign-In")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cb_cancel(this, SpaceModalAction::CancelSsoSignIn, window, cx);
                            }))
                            .into_any_element(),
                        SsoFlowStatus::Starting => Button::new("sso-starting-btn")
                            .primary()
                            .small()
                            .disabled(true)
                            .label("Connecting…")
                            .into_any_element(),
                        _ => Button::new("sso-signin-btn")
                            .primary()
                            .small()
                            .label("Sign in with Browser")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cb_start(this, SpaceModalAction::StartSsoSignIn, window, cx);
                            }))
                            .into_any_element(),
                    }),
            )
            .child(render_sso_status_area(
                modal, arc, palette, mono_font, cx, on_action,
            ))
            .into_any_element()
        }

        AuthMode::AwsProfile => {
            let cb_run = on_action.clone();
            card.when(!modal.discovered_profiles.is_empty(), |col| {
                col.child(
                    v_flex()
                        .gap(px(5.0))
                        .child(field_label("Discovered Profiles (~/.aws)", palette))
                        .child(h_flex().flex_wrap().gap(px(5.0)).children(
                            modal.discovered_profiles.iter().map(|prof| {
                                let selected =
                                    modal.profile_name_input.read(cx).value().as_ref() == prof.name;
                                let name_owned = prof.name.clone();
                                let cb = on_action.clone();
                                h_flex()
                                    .id(SharedString::from(format!("prof-chip-{}", prof.name)))
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .cursor_pointer()
                                    .items_center()
                                    .gap(px(5.0))
                                    .when(selected, |d| {
                                        d.bg(arc.space_accent_soft)
                                            .border_color(arc.space_accent)
                                            .text_color(arc.space_accent)
                                    })
                                    .when(!selected, |d| {
                                        d.bg(palette.subtle_fill)
                                            .border_color(palette.card_border)
                                            .text_color(palette.text_secondary)
                                            .hover(|s| s.bg(palette.subtle_hover))
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cb(
                                            this,
                                            SpaceModalAction::SelectProfile(name_owned.clone()),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .child(prof.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(palette.text_muted)
                                            .child(prof.kind.label()),
                                    )
                            }),
                        )),
                )
            })
            .child(
                h_flex()
                    .gap(px(10.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(4.0))
                            .child(field_label("Profile Name", palette))
                            .child(Input::new(&modal.profile_name_input).small()),
                    )
                    .child(
                        v_flex()
                            .w(px(170.0))
                            .gap(px(4.0))
                            .child(field_label("Region Override", palette))
                            .child(Input::new(&modal.profile_region_input).small()),
                    ),
            )
            .child(
                h_flex()
                    .items_end()
                    .gap(px(8.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(4.0))
                            .child(field_label("Refresh Command (optional)", palette))
                            .child(Input::new(&modal.profile_refresh_cmd_input).small()),
                    )
                    .child(
                        Button::new("profile-run-refresh")
                            .outline()
                            .small()
                            .disabled(modal.refresh_running)
                            .label(if modal.refresh_running {
                                "Running…"
                            } else {
                                "Run Refresh"
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cb_run(this, SpaceModalAction::RunRefreshCommand, window, cx);
                            })),
                    ),
            )
            .when_some(modal.refresh_output.as_ref(), |col, result| {
                let (ok, text) = match result {
                    Ok(out) => {
                        let body = if !out.stdout.trim().is_empty() {
                            out.stdout.trim().to_string()
                        } else if !out.stderr.trim().is_empty() {
                            out.stderr.trim().to_string()
                        } else {
                            format!("Exited with code {:?}", out.exit_code)
                        };
                        (out.success, body)
                    }
                    Err(e) => (false, e.clone()),
                };
                col.child(
                    div()
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(if ok {
                            palette.success.opacity(0.12)
                        } else {
                            palette.danger.opacity(0.12)
                        })
                        .font_family(mono_font.clone())
                        .text_size(px(10.5))
                        .text_color(if ok { palette.success } else { palette.danger })
                        .child(text),
                )
            })
            .into_any_element()
        }

        AuthMode::TempCredentials => {
            let cb_parse = on_action.clone();
            let cb_path = on_action;
            card.child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(field_label("Paste AWS Temporary Credentials", palette))
                            .child(
                                Button::new("paste-parse-btn")
                                    .ghost()
                                    .xsmall()
                                    .label("Parse")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cb_parse(this, SpaceModalAction::ParsePasteNow, window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .h(px(100.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(palette.card_border)
                            .child(Textarea::new(&modal.paste_input).h_full()),
                    ),
            )
            .when_some(modal.parsed_temp.as_ref(), |col, res| match res {
                Ok(creds) => col.child(
                    h_flex()
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(palette.success.opacity(0.12))
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::Check)
                                .size(px(13.0))
                                .text_color(palette.success),
                        )
                        .child(
                            div()
                                .font_family(mono_font.clone())
                                .text_size(px(11.0))
                                .text_color(palette.success)
                                .child(format!(
                                    "Parsed {} (session token: {}) — kept in memory only",
                                    mask_access_key(&creds.access_key_id),
                                    if creds.session_token.is_some() {
                                        "yes"
                                    } else {
                                        "no"
                                    }
                                )),
                        ),
                ),
                Err(e) => col.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.danger)
                        .child(e.clone()),
                ),
            })
            .child(
                h_flex()
                    .gap(px(10.0))
                    .items_end()
                    .child(
                        v_flex()
                            .w(px(130.0))
                            .gap(px(4.0))
                            .child(field_label("Region", palette))
                            .child(Input::new(&modal.paste_region_input).small()),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(4.0))
                            .child(field_label("Endpoint URL (optional)", palette))
                            .child(Input::new(&modal.paste_endpoint_input).small()),
                    )
                    .child(render_checkbox(
                        "paste-path-style",
                        "Path-style",
                        modal.paste_force_path_style,
                        palette,
                        cx,
                        move |this, window, cx| {
                            cb_path(this, SpaceModalAction::TogglePastePathStyle, window, cx);
                        },
                    )),
            )
            .into_any_element()
        }

        AuthMode::StaticKey => {
            let cb_path = on_action.clone();
            card.child(
                v_flex()
                    .gap(px(5.0))
                    .child(field_label("Provider Preset", palette))
                    .child(h_flex().flex_wrap().gap(px(5.0)).children(
                        PROVIDER_PRESETS.iter().map(|preset| {
                            let active = modal
                                .static_preset
                                .as_deref()
                                .is_some_and(|p| p.eq_ignore_ascii_case(preset.id));
                            let id = preset.id;
                            let cb = on_action.clone();
                            div()
                                .id(SharedString::from(format!("preset-{id}")))
                                .h(px(25.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .border_1()
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .when(active, |d| {
                                    d.bg(arc.space_accent_soft)
                                        .border_color(arc.space_accent)
                                        .text_color(arc.space_accent)
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                })
                                .when(!active, |d| {
                                    d.bg(palette.subtle_fill)
                                        .border_color(palette.card_border)
                                        .text_color(palette.text_secondary)
                                        .hover(|s| s.bg(palette.subtle_hover))
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cb(this, SpaceModalAction::ApplyPreset(id), window, cx);
                                }))
                                .child(preset.label)
                        }),
                    )),
            )
            .child(
                h_flex()
                    .gap(px(10.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(4.0))
                            .child(field_label("Access Key ID", palette))
                            .child(Input::new(&modal.static_access_key_input).small()),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(4.0))
                            .child(field_label(
                                "Secret Access Key (Credential Manager)",
                                palette,
                            ))
                            .child(Input::new(&modal.static_secret_key_input).small()),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(10.0))
                    .items_end()
                    .child(
                        v_flex()
                            .w(px(130.0))
                            .gap(px(4.0))
                            .child(field_label("Region", palette))
                            .child(Input::new(&modal.static_region_input).small()),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(4.0))
                            .child(field_label("Endpoint URL (optional)", palette))
                            .child(Input::new(&modal.static_endpoint_input).small()),
                    )
                    .child(render_checkbox(
                        "static-path-style",
                        "Path-style",
                        modal.static_force_path_style,
                        palette,
                        cx,
                        move |this, window, cx| {
                            cb_path(this, SpaceModalAction::ToggleStaticPathStyle, window, cx);
                        },
                    )),
            )
            .into_any_element()
        }
    }
}

fn render_sso_status_area<V: 'static>(
    modal: &SpaceModalState,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    mono_font: SharedString,
    cx: &mut Context<V>,
    on_action: impl Fn(&mut V, SpaceModalAction, &mut Window, &mut Context<V>) + Clone + 'static,
) -> AnyElement {
    match &modal.sso_flow {
        SsoFlowStatus::Idle => {
            if !modal.sso_selected_account_id.is_empty() && !modal.sso_selected_role_name.is_empty()
            {
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_secondary)
                    .child(format!(
                        "Configured: {} ({}) · {}",
                        modal.sso_selected_account_name,
                        modal.sso_selected_account_id,
                        modal.sso_selected_role_name
                    ))
                    .into_any_element()
            } else {
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child("Uses AWS IAM Identity Center device authorization and stores tokens in ~/.aws/sso/cache/.")
                    .into_any_element()
            }
        }
        SsoFlowStatus::Starting => h_flex()
            .items_center()
            .gap(px(8.0))
            .child(Spinner::new().xsmall())
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.text_secondary)
                    .child("Registering client with AWS SSO…"),
            )
            .into_any_element(),
        SsoFlowStatus::Polling { start, .. } => {
            let url = start.verification_uri_complete.clone();
            let cb_open = on_action;
            v_flex()
                .p(px(10.0))
                .gap(px(6.0))
                .rounded(px(7.0))
                .bg(arc.space_accent_soft)
                .border_1()
                .border_color(arc.space_accent)
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(Spinner::new().xsmall())
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child("Waiting for browser approval…"),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .font_family(mono_font)
                                .text_size(px(15.0))
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .text_color(arc.space_accent)
                                .child(start.user_code.clone()),
                        )
                        .child(
                            Button::new("sso-open-browser-again")
                                .outline()
                                .xsmall()
                                .label("Open Verification URL")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cb_open(
                                        this,
                                        SpaceModalAction::OpenSsoUrl(url.clone()),
                                        window,
                                        cx,
                                    );
                                })),
                        ),
                )
                .into_any_element()
        }
        SsoFlowStatus::Authenticated {
            accounts,
            roles,
            loading_roles,
            ..
        } => v_flex()
            .gap(px(8.0))
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(field_label("Select Account", palette))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(5.0))
                            .children(accounts.iter().map(|acc| {
                                let active = modal.sso_selected_account_id == acc.account_id;
                                let id = acc.account_id.clone();
                                let name = acc.account_name.clone();
                                let cb = on_action.clone();
                                div()
                                    .id(SharedString::from(format!("sso-acc-{}", acc.account_id)))
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .when(active, |d| {
                                        d.bg(arc.space_accent_soft)
                                            .border_color(arc.space_accent)
                                            .text_color(arc.space_accent)
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    })
                                    .when(!active, |d| {
                                        d.bg(palette.subtle_fill)
                                            .border_color(palette.card_border)
                                            .text_color(palette.text_secondary)
                                            .hover(|s| s.bg(palette.subtle_hover))
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cb(
                                            this,
                                            SpaceModalAction::SelectSsoAccount(
                                                id.clone(),
                                                name.clone(),
                                            ),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(format!("{} ({})", acc.account_name, acc.account_id))
                            })),
                    ),
            )
            .when(*loading_roles, |col| {
                col.child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(Spinner::new().xsmall())
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(palette.text_muted)
                                .child("Loading roles…"),
                        ),
                )
            })
            .when(!roles.is_empty(), |col| {
                col.child(
                    v_flex()
                        .gap(px(4.0))
                        .child(field_label("Select Role", palette))
                        .child(h_flex().flex_wrap().gap(px(5.0)).children(roles.iter().map(
                            |role| {
                                let active = modal.sso_selected_role_name == role.role_name;
                                let rname = role.role_name.clone();
                                let cb = on_action.clone();
                                div()
                                    .id(SharedString::from(format!("sso-role-{}", role.role_name)))
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .when(active, |d| {
                                        d.bg(arc.space_accent_soft)
                                            .border_color(arc.space_accent)
                                            .text_color(arc.space_accent)
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    })
                                    .when(!active, |d| {
                                        d.bg(palette.subtle_fill)
                                            .border_color(palette.card_border)
                                            .text_color(palette.text_secondary)
                                            .hover(|s| s.bg(palette.subtle_hover))
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cb(
                                            this,
                                            SpaceModalAction::SelectSsoRole(rname.clone()),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(role.role_name.clone())
                            },
                        ))),
                )
            })
            .into_any_element(),
        SsoFlowStatus::Failed(msg) => div()
            .text_size(px(11.0))
            .text_color(palette.danger)
            .child(msg.clone())
            .into_any_element(),
    }
}

fn field_label(text: &'static str, palette: StudioPalette) -> AnyElement {
    div()
        .text_size(px(10.5))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(palette.text_secondary)
        .child(text)
        .into_any_element()
}

fn render_checkbox<V: 'static>(
    id: &'static str,
    label: &'static str,
    checked: bool,
    palette: StudioPalette,
    cx: &mut Context<V>,
    on_toggle: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> AnyElement {
    h_flex()
        .id(id)
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(if checked {
            palette.accent
        } else {
            palette.card_border
        })
        .bg(if checked {
            palette.accent_soft
        } else {
            palette.subtle_fill
        })
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            on_toggle(this, window, cx);
        }))
        .child(
            div()
                .size(px(13.0))
                .rounded(px(3.5))
                .border_1()
                .border_color(if checked {
                    palette.accent
                } else {
                    palette.text_muted
                })
                .bg(if checked {
                    palette.accent
                } else {
                    gpui_kit::transparent_black()
                })
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |b| {
                    b.child(
                        Icon::new(IconName::Check)
                            .size(px(9.5))
                            .text_color(rgb(0x04231A)),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(palette.text_primary)
                .child(label),
        )
        .into_any_element()
}
