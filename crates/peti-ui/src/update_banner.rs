use std::path::PathBuf;

use gpui_kit::{AnyElement, Context};
use studio_shell::update_banner as shell;
pub use studio_shell::update_banner::{UpdatePhase, UpdateState};
use studio_update::{DEFAULT_CHECKSUMS_ASSET, UpdateConfig};

use crate::studio::PetiView;
use crate::theme::StudioPalette;

pub const PETI_UPDATE_CONFIG: UpdateConfig = UpdateConfig {
    app_name: "Peti",
    repository: "dwifuady/peti",
    app_exe: "peti.exe",
    asset_prefix: "Peti",
    user_agent_name: "Peti",
    current_version: env!("CARGO_PKG_VERSION"),
    allow_debug_env_var: "PETI_ALLOW_DEBUG_UPDATE",
    inno_uninstall_key: Some(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{C7A9E412-5B3F-48D1-A62E-9F10B8C3D5E2}_is1",
    ),
    checksums_asset: DEFAULT_CHECKSUMS_ASSET,
};

pub(crate) fn new_update_state(updates_root: PathBuf) -> UpdateState {
    UpdateState::new(PETI_UPDATE_CONFIG, updates_root)
}

pub(crate) fn render_update_banner(
    state: &UpdateState,
    palette: StudioPalette,
    cx: &mut Context<PetiView>,
) -> AnyElement {
    let entity_dismiss = cx.entity().downgrade();
    let entity_act = cx.entity().downgrade();
    shell::render_update_banner(
        state,
        palette,
        move |_, _, cx| {
            let _ = entity_dismiss.update(cx, |this, cx| {
                this.dismiss_update_notice(cx);
            });
        },
        move |_, _, cx| {
            let _ = entity_act.update(cx, |this, cx| {
                this.act_on_update(cx);
            });
        },
    )
}

impl PetiView {
    pub(crate) fn run_launch_update_check(&mut self, cx: &mut Context<Self>) {
        if !self.update.supported() || !self.check_for_updates || self.update.busy() {
            return;
        }
        self.start_update_check(false, cx);
    }

    pub(crate) fn check_for_updates_now(&mut self, cx: &mut Context<Self>) {
        if !self.update.supported() || self.update.busy() {
            return;
        }
        self.update.dismissed = false;
        self.start_update_check(true, cx);
    }

    fn start_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        let root = self.update.service().updates_root().to_path_buf();
        let mut state = std::mem::replace(&mut self.update, new_update_state(root));
        shell::spawn_update_check(
            cx,
            &mut state,
            manual,
            |this| &mut this.update,
            |_this, _status, _manual, _cx| {},
        );
        self.update = state;
    }

    pub(crate) fn act_on_update(&mut self, cx: &mut Context<Self>) {
        let root = self.update.service().updates_root().to_path_buf();
        let mut state = std::mem::replace(&mut self.update, new_update_state(root));
        shell::spawn_update_action(
            cx,
            &mut state,
            |this| &mut this.update,
            |this, cx| {
                this.persist_tabs();
                let _ = cx;
            },
        );
        self.update = state;
    }

    pub(crate) fn dismiss_update_notice(&mut self, cx: &mut Context<Self>) {
        self.update.dismiss();
        cx.notify();
    }

    pub(crate) fn set_check_for_updates(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.check_for_updates == enabled {
            return;
        }
        self.check_for_updates = enabled;
        let _ = self.storage.save_bool_state("check_for_updates", enabled);
        cx.notify();
    }
}
