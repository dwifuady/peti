#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod command_palette;
mod confirm_modal;
mod inspector;
mod move_modal;
mod presign_modal;
mod settings_page;
mod space_modal;
mod studio;
mod tabs;
mod theme;
mod transfers_panel;
mod update_banner;

use std::sync::Arc;

use gpui_kit::AppContext as _;
use gpui_kit::assets::AllAssets;
use peti_core::secrets::WindowsCredentialStore;
use peti_core::storage::Storage;
use studio_shell::window::mica_window_options;

use crate::studio::PetiView;

fn main() {
    let storage = Storage::open_default().expect("failed to initialize Peti SQLite database");
    let secrets = Arc::new(WindowsCredentialStore::new());
    let saved_placement = storage.load_window_placement();
    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("failed to start Tokio runtime"),
    );

    gpui_kit::application()
        .with_assets(AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let options = mica_window_options(saved_placement.as_ref(), cx);
            gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("Peti");
                cx.new(|cx| PetiView::new(storage, secrets.clone(), rt.clone(), window, cx))
            })
            .expect("failed to open Peti window");
            cx.activate(true);
        });
}
