use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use peti_core::ThemePreference;
use studio_shell::settings::{
    AgentClientKind, SettingsNavItem, find_mcp_binary, format_mcp_agent_command, render_about_card,
    render_settings_shell, render_update_check_toggle,
};
use studio_update::InstallKind;

use crate::studio::PetiView;
use crate::theme::{ArcSpaceTheme, StudioPalette};
use crate::update_banner::{UpdatePhase, UpdateState};

const MCP_TOOLS_SUMMARY: &[(&str, &str)] = &[
    ("list_spaces", "List configured Spaces (no secrets)"),
    ("list_buckets", "List buckets merged with manual_buckets"),
    ("list_objects", "List folders and objects with pagination"),
    ("head_object", "Inspect metadata, headers, and tags"),
    ("read_object", "Range-bounded text read (max 1 MiB)"),
    ("presign_url", "Generate SigV4 presigned GET URL"),
    ("download_file", "Atomic .part streaming download"),
    (
        "upload_file",
        "Upload file (blocked if read-only/protected)",
    ),
    (
        "delete_object",
        "Delete object (blocked if read-only/protected)",
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    Appearance,
    Mcp,
    Updates,
    About,
}

pub struct SettingsPageState {
    pub active_section: SettingsSection,
    pub section_gen: u64,
    pub nav_collapsed: bool,
    pub mcp_read_only: bool,
    pub mcp_client: AgentClientKind,
}

impl Default for SettingsPageState {
    fn default() -> Self {
        Self {
            active_section: SettingsSection::Appearance,
            section_gen: 0,
            nav_collapsed: false,
            mcp_read_only: true,
            mcp_client: AgentClientKind::ClaudeCode,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_settings_page(
    page: &SettingsPageState,
    theme_pref: ThemePreference,
    check_for_updates: bool,
    update: &UpdateState,
    db_path: &Path,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    window: &mut Window,
    cx: &mut Context<PetiView>,
) -> AnyElement {
    let active_section = page.active_section;
    let nav_items = vec![
        SettingsNavItem {
            id: "appearance",
            label: "Appearance",
            icon: IconName::Palette,
            selected: active_section == SettingsSection::Appearance,
        },
        SettingsNavItem {
            id: "mcp",
            label: "MCP Server",
            icon: IconName::Terminal,
            selected: active_section == SettingsSection::Mcp,
        },
        SettingsNavItem {
            id: "updates",
            label: "Updates",
            icon: IconName::RefreshCw,
            selected: active_section == SettingsSection::Updates,
        },
        SettingsNavItem {
            id: "about",
            label: "About",
            icon: IconName::Info,
            selected: active_section == SettingsSection::About,
        },
    ];

    let inner = match active_section {
        SettingsSection::Appearance => render_appearance_section(theme_pref, arc, palette, cx),
        SettingsSection::Mcp => render_mcp_section(page, arc, palette, cx),
        SettingsSection::Updates => {
            render_updates_section(check_for_updates, update, palette, cx)
        }
        SettingsSection::About => render_about_card(
            "Peti",
            "Native Windows Object Storage Explorer for AWS S3 and S3-compatible services.",
            env!("CARGO_PKG_VERSION"),
            "MIT License",
            "SQLite store (no secrets or session tokens stored here)",
            db_path,
            Some(
                "Static secret keys are stored exclusively in Windows Credential Manager. Temporary session tokens stay in memory only."
                    .into(),
            ),
            palette,
            cx,
        ),
    };

    let content = v_flex()
        .size_full()
        .gap_4()
        .child(
            h_flex()
                .max_w(px(680.0))
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("SETTINGS"),
                )
                .child(
                    Button::new("settings-back-browser")
                        .outline()
                        .small()
                        .label("Back to Browser")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_settings(cx);
                        })),
                ),
        )
        .child(div().flex_1().min_h_0().child(inner))
        .into_any_element();

    let entity_toggle = cx.entity().downgrade();
    let entity_select = cx.entity().downgrade();

    render_settings_shell(
        page.nav_collapsed,
        page.section_gen,
        arc,
        palette,
        nav_items,
        content,
        window,
        cx,
        move |_, _, cx| {
            let _ = entity_toggle.update(cx, |this, cx| {
                this.settings_page.nav_collapsed = !this.settings_page.nav_collapsed;
                cx.notify();
            });
        },
        move |id, _, cx| {
            let section = match id {
                "appearance" => SettingsSection::Appearance,
                "mcp" => SettingsSection::Mcp,
                "updates" => SettingsSection::Updates,
                _ => SettingsSection::About,
            };
            let _ = entity_select.update(cx, |this, cx| {
                this.settings_page.active_section = section;
                this.settings_page.section_gen = this.settings_page.section_gen.wrapping_add(1);
                cx.notify();
            });
        },
    )
}

fn render_appearance_section(
    theme_pref: ThemePreference,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    cx: &mut Context<PetiView>,
) -> AnyElement {
    let theme_card = |id: &'static str,
                      label: &'static str,
                      icon: IconName,
                      pref: ThemePreference,
                      cx: &mut Context<PetiView>| {
        let active = theme_pref == pref;
        h_flex()
            .id(id)
            .h(px(40.0))
            .px(px(14.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(if active {
                arc.space_accent
            } else {
                palette.hairline
            })
            .bg(if active {
                arc.space_accent_soft
            } else {
                palette.card_bg
            })
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .hover(|s| {
                if active {
                    s
                } else {
                    s.bg(palette.subtle_hover)
                }
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_theme(pref, window, cx);
            }))
            .child(Icon::new(icon).size(px(14.0)).text_color(if active {
                arc.space_accent
            } else {
                palette.text_secondary
            }))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(if active {
                        gpui_kit::FontWeight::SEMIBOLD
                    } else {
                        gpui_kit::FontWeight::MEDIUM
                    })
                    .text_color(if active {
                        arc.space_accent
                    } else {
                        palette.text_primary
                    })
                    .child(label),
            )
    };

    div()
        .id("settings-appearance-scroll")
        .size_full()
        .overflow_y_scroll()
        .child(
            v_flex()
                .max_w(px(680.0))
                .gap_4()
                .pb_6()
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(20.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Appearance"),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child("Choose Light, Dark, or follow your Windows system theme."),
                        ),
                )
                .child(
                    v_flex()
                        .p_4()
                        .gap_3()
                        .rounded(px(8.0))
                        .bg(palette.card_bg)
                        .border_1()
                        .border_color(palette.card_border)
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Theme"),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(theme_card(
                                    "theme-opt-system",
                                    "System",
                                    IconName::SunMoon,
                                    ThemePreference::System,
                                    cx,
                                ))
                                .child(theme_card(
                                    "theme-opt-dark",
                                    "Dark",
                                    IconName::Moon,
                                    ThemePreference::Dark,
                                    cx,
                                ))
                                .child(theme_card(
                                    "theme-opt-light",
                                    "Light",
                                    IconName::Sun,
                                    ThemePreference::Light,
                                    cx,
                                )),
                        ),
                ),
        )
        .into_any_element()
}

fn build_mcp_config_json(command: &str, read_only: bool) -> String {
    let mut server = serde_json::Map::new();
    server.insert(
        "command".to_string(),
        serde_json::Value::String(command.to_string()),
    );
    if read_only {
        server.insert("args".to_string(), serde_json::json!(["--read-only"]));
    }
    let root = serde_json::json!({
        "mcpServers": {
            "peti": server
        }
    });
    serde_json::to_string_pretty(&root).unwrap_or_default()
}

fn render_mcp_section(
    page: &SettingsPageState,
    arc: ArcSpaceTheme,
    palette: StudioPalette,
    cx: &mut Context<PetiView>,
) -> AnyElement {
    let mono_font = cx.theme().mono_font_family.clone();
    let detected = find_mcp_binary("peti-mcp");
    let mcp_exists = detected.is_some();
    let display_path = detected
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "peti-mcp.exe (not found — run `cargo build -p peti-mcp`)".to_string());
    let command_str = detected
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "peti-mcp".to_string());

    let extra_args: Vec<String> = if page.mcp_read_only {
        vec!["--read-only".to_string()]
    } else {
        Vec::new()
    };

    let client_cmd =
        format_mcp_agent_command(page.mcp_client, "peti", detected.as_deref(), &extra_args);
    let config_json = build_mcp_config_json(&command_str, page.mcp_read_only);

    let path_copy = command_str.clone();
    let client_cmd_copy = client_cmd.clone();
    let config_json_copy = config_json.clone();

    div()
        .id("settings-mcp-scroll")
        .size_full()
        .overflow_y_scroll()
        .child(
            v_flex()
                .max_w(px(680.0))
                .gap_4()
                .pb_6()
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(20.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("MCP Server"),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child(
                                    "Connect AI coding agents directly to your Peti S3 Spaces over stdio.",
                                ),
                        ),
                )
                .child(
                    v_flex()
                        .p_4()
                        .gap_3()
                        .rounded(px(8.0))
                        .bg(palette.card_bg)
                        .border_1()
                        .border_color(palette.card_border)
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(palette.text_primary)
                                                .child("Server Binary"),
                                        )
                                        .child(
                                            h_flex()
                                                .px(px(7.0))
                                                .h(px(20.0))
                                                .rounded(px(999.0))
                                                .items_center()
                                                .gap(px(4.0))
                                                .bg(if mcp_exists {
                                                    arc.space_accent_soft
                                                } else {
                                                    palette.subtle_hover
                                                })
                                                .child(
                                                    Icon::new(if mcp_exists {
                                                        IconName::CircleCheck
                                                    } else {
                                                        IconName::CircleAlert
                                                    })
                                                    .size(px(11.0))
                                                    .text_color(if mcp_exists {
                                                        arc.space_accent
                                                    } else {
                                                        palette.text_muted
                                                    }),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(if mcp_exists {
                                                            arc.space_accent
                                                        } else {
                                                            palette.text_muted
                                                        })
                                                        .child(if mcp_exists {
                                                            "Ready"
                                                        } else {
                                                            "Build required"
                                                        }),
                                                ),
                                        ),
                                )
                                .child(
                                    Button::new("mcp-copy-path")
                                        .outline()
                                        .small()
                                        .icon(Icon::new(IconName::Copy).size(px(12.0)))
                                        .label("Copy Path")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.copy_text_with_status(
                                                &path_copy,
                                                "Copied MCP binary path.",
                                                cx,
                                            );
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(6.0))
                                .bg(arc.canvas_surface)
                                .border_1()
                                .border_color(palette.hairline_subtle)
                                .font_family(mono_font.clone())
                                .text_size(px(11.5))
                                .text_color(palette.text_primary)
                                .child(SharedString::from(display_path)),
                        )
                        .child(div().h(px(1.0)).w_full().bg(palette.card_border))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(palette.text_primary)
                                                .child("Read-Only Mode (--read-only)"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(palette.text_muted)
                                                .child(
                                                    "Adds --read-only to block upload_file and delete_object across all Spaces.",
                                                ),
                                        ),
                                )
                                .child(
                                    Switch::new("mcp-readonly-switch")
                                        .checked(page.mcp_read_only)
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.settings_page.mcp_read_only = *checked;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .child(
                    v_flex()
                        .p_4()
                        .gap_3()
                        .rounded(px(8.0))
                        .bg(palette.card_bg)
                        .border_1()
                        .border_color(palette.card_border)
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("Quick Agent Setup"),
                                )
                                .child(
                                    Button::new("mcp-copy-agent-cmd")
                                        .primary()
                                        .small()
                                        .icon(Icon::new(IconName::Copy).size(px(12.0)))
                                        .label("Copy")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.copy_text_with_status(
                                                &client_cmd_copy,
                                                "Copied MCP setup command.",
                                                cx,
                                            );
                                        })),
                                ),
                        )
                        .child(h_flex().gap(px(6.0)).children(AgentClientKind::ALL.into_iter().map(
                            |client| {
                                let active = page.mcp_client == client;
                                div()
                                    .id(SharedString::from(format!("mcp-client-{}", client.id())))
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .when(active, |d| {
                                        d.bg(arc.space_accent_soft)
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(arc.space_accent)
                                    })
                                    .when(!active, |d| {
                                        d.bg(palette.subtle_fill)
                                            .text_color(palette.text_secondary)
                                            .hover(|s| s.bg(palette.subtle_hover))
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings_page.mcp_client = client;
                                        cx.notify();
                                    }))
                                    .child(client.label())
                            },
                        )))
                        .child(
                            div()
                                .w_full()
                                .px(px(12.0))
                                .py(px(10.0))
                                .rounded(px(6.0))
                                .bg(arc.canvas_surface)
                                .border_1()
                                .border_color(palette.hairline_subtle)
                                .font_family(mono_font.clone())
                                .text_size(px(11.5))
                                .text_color(palette.text_primary)
                                .child(SharedString::from(client_cmd)),
                        ),
                )
                .child(
                    v_flex()
                        .p_4()
                        .gap_3()
                        .rounded(px(8.0))
                        .bg(palette.card_bg)
                        .border_1()
                        .border_color(palette.card_border)
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("JSON Configuration"),
                                )
                                .child(
                                    Button::new("mcp-copy-json")
                                        .outline()
                                        .small()
                                        .icon(Icon::new(IconName::Copy).size(px(12.0)))
                                        .label("Copy JSON")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.copy_text_with_status(
                                                &config_json_copy,
                                                "Copied MCP JSON config.",
                                                cx,
                                            );
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .px(px(12.0))
                                .py(px(10.0))
                                .rounded(px(6.0))
                                .bg(arc.canvas_surface)
                                .border_1()
                                .border_color(palette.hairline_subtle)
                                .font_family(mono_font.clone())
                                .text_size(px(11.5))
                                .text_color(palette.text_primary)
                                .child(SharedString::from(config_json)),
                        ),
                )
                .child(
                    v_flex()
                        .p_4()
                        .gap_2p5()
                        .rounded(px(8.0))
                        .bg(palette.card_bg)
                        .border_1()
                        .border_color(palette.card_border)
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Icon::new(IconName::Shield)
                                        .size(px(14.0))
                                        .text_color(arc.space_accent),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("Exposed Tools & Guardrails"),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette.text_muted)
                                .child(
                                    "Protected Spaces unconditionally block upload_file and delete_object even when --read-only is off. Raw AWS secrets and session tokens are never returned.",
                                ),
                        )
                        .child(
                            v_flex()
                                .pt_1()
                                .gap_1()
                                .children(MCP_TOOLS_SUMMARY.iter().map(|(name, desc)| {
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .w(px(118.0))
                                                .flex_shrink_0()
                                                .font_family(mono_font.clone())
                                                .text_size(px(11.0))
                                                .text_color(palette.text_primary)
                                                .child(*name),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(palette.text_muted)
                                                .child(*desc),
                                        )
                                })),
                        ),
                ),
        )
        .into_any_element()
}

fn render_updates_section(
    check_for_updates: bool,
    update: &UpdateState,
    palette: StudioPalette,
    cx: &mut Context<PetiView>,
) -> AnyElement {
    let supported = update.supported();
    let busy = update.busy();
    let version = update.current_version().to_string();
    let install_kind = match update.install_kind() {
        InstallKind::Installer => "Installer",
        InstallKind::Portable => "Portable",
    };
    let status = update.status_line(check_for_updates);
    let can_act = update.can_act()
        && matches!(
            update.phase,
            UpdatePhase::Available | UpdatePhase::ReadyToInstall
        );
    let action_label = match update.phase {
        UpdatePhase::ReadyToInstall => "Install & Restart",
        UpdatePhase::Available => "Download",
        _ => "",
    };
    let is_downloading = update.phase == UpdatePhase::Downloading;

    let entity_toggle = cx.entity().downgrade();

    div()
        .id("settings-updates-scroll")
        .size_full()
        .overflow_y_scroll()
        .child(
            v_flex()
                .max_w(px(680.0))
                .gap_4()
                .pb_6()
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(20.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Updates"),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child(
                                    "Keep Peti up to date with SHA-256 verified GitHub Releases.",
                                ),
                        ),
                )
                .child(
                    v_flex()
                        .p_4()
                        .gap_3p5()
                        .rounded(px(8.0))
                        .bg(palette.card_bg)
                        .border_1()
                        .border_color(palette.card_border)
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(13.5))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(palette.text_primary)
                                                .child(format!("Peti {version}")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(palette.text_muted)
                                                .child(format!("Install type: {install_kind}")),
                                        ),
                                )
                                .when(supported, |row| {
                                    row.child(render_update_check_toggle(
                                        "peti-updates-auto-check",
                                        check_for_updates,
                                        palette,
                                        move |enabled, _, cx| {
                                            let _ = entity_toggle.update(cx, |this, cx| {
                                                this.set_check_for_updates(enabled, cx);
                                            });
                                        },
                                    ))
                                }),
                        )
                        .when(supported, |col| {
                            col.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(palette.text_muted)
                                    .child(
                                        "Check automatically on startup. No Space names, bucket details, or credentials are sent.",
                                    ),
                            )
                        })
                        .child(div().h(px(1.0)).w_full().bg(palette.card_border))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(palette.text_secondary)
                                                .child(SharedString::from(if supported {
                                                    status
                                                } else {
                                                    "Automatic updates are disabled in this build (set PETI_ALLOW_DEBUG_UPDATE=1 in debug builds)."
                                                        .to_string()
                                                })),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .when(is_downloading, |btns| {
                                            btns.child(
                                                Button::new("updates-cancel-download")
                                                    .outline()
                                                    .small()
                                                    .label("Cancel")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.dismiss_update_notice(cx);
                                                    })),
                                            )
                                        })
                                        .when(can_act, |btns| {
                                            btns.child(
                                                Button::new("updates-install-action")
                                                    .primary()
                                                    .small()
                                                    .label(action_label)
                                                    .disabled(busy)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.act_on_update(cx);
                                                    })),
                                            )
                                        })
                                        .child(
                                            Button::new("updates-check-now")
                                                .outline()
                                                .small()
                                                .label("Check for Updates")
                                                .disabled(!supported || busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.check_for_updates_now(cx);
                                                })),
                                        ),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child(
                            "Downloads are verified against the SHA256SUMS.txt file published with each release. An update that fails verification is never installed.",
                        ),
                ),
        )
        .into_any_element()
}
