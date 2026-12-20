use chrono::{DateTime, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::{App, Hsla, Window};
use peti_core::ThemePreference;
pub use studio_shell::theme::{ArcSpaceTheme, StudioPalette, parse_hex_color_or};
use studio_shell::theme::{StudioThemeConfig, apply_studio_theme};

pub const PETI_THEME_CONFIG: StudioThemeConfig = StudioThemeConfig {
    mono_font_size: 12.5,
    dark_property_color: "#E2E4EC",
    light_property_color: "#262626",
    dark_theme_name: "Peti Dark",
    light_theme_name: "Peti Light",
};

pub fn apply_peti_theme(mode: ThemePreference, window: Option<&mut Window>, cx: &mut App) {
    apply_studio_theme(mode, &PETI_THEME_CONFIG, window, cx);
}

pub fn parse_hex_color(hex: &str) -> Hsla {
    parse_hex_color_or(hex, 0x3B82F6)
}

pub fn format_timestamp(dt: Option<DateTime<Utc>>) -> String {
    match dt {
        Some(ts) => ts.format("%Y-%m-%d %H:%M").to_string(),
        None => "—".to_string(),
    }
}

pub fn file_icon_for_name(name: &str, is_folder: bool) -> IconName {
    if is_folder {
        return IconName::Folder;
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "json" | "yaml" | "yml" | "toml" | "xml" => IconName::Braces,
        "rs" | "js" | "ts" | "tsx" | "py" | "sh" | "ps1" | "sql" | "html" | "css" => IconName::Code,
        "csv" | "tsv" | "jsonl" | "ndjson" => IconName::Table2,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "pdf" | "md" | "txt"
        | "log" => IconName::FileText,
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" => IconName::Box,
        _ => IconName::File,
    }
}

pub fn format_speed(bps: f64) -> String {
    if bps <= 0.0 {
        return "—".to_string();
    }
    if bps < 1024.0 {
        format!("{bps:.0} B/s")
    } else if bps < 1024.0 * 1024.0 {
        format!("{:.1} KB/s", bps / 1024.0)
    } else {
        format!("{:.1} MB/s", bps / (1024.0 * 1024.0))
    }
}
