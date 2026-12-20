use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{EditorState, Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, ExternalPaths, FocusHandle,
    Focusable, Image, ImageFormat, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, PathPromptOptions, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, WindowControlArea, div,
    img, px, rgb, transparent_black, uniform_list,
};
use peti_core::auth::paste::parse_pasted_credentials;
use peti_core::auth::presets::find_preset;
use peti_core::auth::profile::run_refresh_command;
use peti_core::auth::sso::{
    list_sso_account_roles, list_sso_accounts, open_browser_url, poll_device_auth_token,
    start_device_auth,
};
use peti_core::auth::{AuthConfig, AuthMode, SessionCredentialCache};
use peti_core::guardrails::{MutationAction, ProtectedConfirmation};
use peti_core::preview::{PreviewData, fetch_object_preview, format_bytes};
use peti_core::s3::{
    ObjectEntry, PresignTtl, S3Uri, build_s3_client, create_folder, delete_objects,
    get_object_tagging, head_object, list_buckets, list_object_versions, list_objects_v2,
    move_object, object_https_url, presign_get_url, restore_object_version,
};
use peti_core::secrets::{SecretStore, space_secret_key};
use peti_core::storage::{Bookmark, Space, Storage};
use peti_core::transfers::{TransferItem, TransferManager, collect_upload_targets};
use studio_core::{ThemePreference, WindowMode, WindowPlacementState, workspace_monogram};
use studio_preview::{
    ImageKind, ImageViewerAction, ImageViewerState, PdfPageMode, PdfViewerAction, PdfViewerState,
    decode_image_bytes, parse_and_render_pdf,
};
use studio_shell::frame::{render_rounded_canvas, render_status_strip};
use studio_shell::modal::restore_root_focus;
use studio_shell::rail::{
    RailPeekEffect, RailPeekState, SpaceSwipeGesture, render_rail_container,
    render_rail_peek_trigger, render_rail_top_controls, workspace_icon_name,
};
use studio_shell::window::{
    ARC_COLLAPSED_CHROME_HEIGHT, render_app_title_bar, render_arc_studio_top_chrome,
    render_window_controls,
};
use uuid::Uuid;

use crate::command_palette::{
    CommandPaletteState, PaletteAction, PaletteItem, PaletteSnapshot, build_palette_items,
    render_command_palette,
};
use crate::confirm_modal::{
    ConfirmModalAction, ConfirmModalState, PendingConfirmationKind, render_confirm_modal,
};
use crate::inspector::{
    AsyncLoadState, InspectorAction, InspectorContent, InspectorState, render_inspector_panel,
};
use crate::move_modal::{MoveModalAction, MoveModalState, render_move_modal};
use crate::presign_modal::{PresignModalAction, PresignModalState, render_presign_modal};
use crate::settings_page::{SettingsPageState, render_settings_page};
use crate::space_modal::{SpaceModalAction, SpaceModalState, SsoFlowStatus, render_space_modal};
use crate::tabs::{SortColumn, TabBarAction, TabState, render_tab_bar};
use crate::theme::{
    ArcSpaceTheme, StudioPalette, apply_peti_theme, file_icon_for_name, format_timestamp,
    parse_hex_color,
};
use crate::transfers_panel::{TransfersPanelAction, render_transfers_panel};
use crate::update_banner::{UpdateState, new_update_state, render_update_banner};

const APP_ICON_PNG: &[u8] = include_bytes!("../assets/app_icon.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceView {
    Browser,
    Settings,
}

#[derive(Debug, Clone)]
struct RowContextMenu {
    position: Point<Pixels>,
    bucket: String,
    entry: ObjectEntry,
}

pub struct PetiView {
    pub(crate) storage: Storage,
    secrets: Arc<dyn SecretStore>,
    sessions: SessionCredentialCache,
    transfers: TransferManager,
    rt: Arc<tokio::runtime::Runtime>,
    app_icon: Arc<Image>,
    focus_handle: FocusHandle,

    theme_pref: ThemePreference,
    spaces: Vec<Space>,
    active_space_id: Option<String>,
    view_mode: WorkspaceView,
    pub(crate) settings_page: SettingsPageState,
    pub(crate) check_for_updates: bool,
    pub(crate) update: UpdateState,

    rail_open: bool,
    rail_toggle_gen: u64,
    rail_peek: RailPeekState,
    swipe: SpaceSwipeGesture,

    drawer_open: bool,
    inspector_open: bool,
    transfers_open: bool,

    buckets: Vec<String>,
    bucket_filter: Entity<InputState>,
    new_bucket_open: bool,
    new_bucket_input: Entity<InputState>,
    is_loading_buckets: bool,

    bookmarks: Vec<Bookmark>,
    renaming_bookmark_id: Option<String>,
    rename_bookmark_input: Entity<InputState>,

    // Multi-tab state
    tabs: Vec<TabState>,
    active_tab_id: Option<String>,

    path_input: Entity<InputState>,
    object_filter: Entity<InputState>,
    session_expired_msg: Option<String>,
    status_note: Option<String>,
    suppress_filter_sync: bool,

    new_folder_open: bool,
    new_folder_input: Entity<InputState>,
    row_context_menu: Option<RowContextMenu>,

    confirm_modal: Option<ConfirmModalState>,
    confirm_modal_sub: Option<Subscription>,
    presign_modal: Option<PresignModalState>,
    move_modal: Option<MoveModalState>,
    move_modal_sub: Option<Subscription>,
    palette: Option<CommandPaletteState>,
    palette_sub: Option<Subscription>,

    space_modal: Option<SpaceModalState>,
    space_modal_paste_sub: Option<Subscription>,
    last_placement: Option<WindowPlacementState>,
    inspector: InspectorState,
    transfer_snapshot: Vec<TransferItem>,
    transfer_polling: bool,
    _subs: Vec<Subscription>,
}

impl Focusable for PetiView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PetiView {
    pub fn new(
        storage: Storage,
        secrets: Arc<dyn SecretStore>,
        rt: Arc<tokio::runtime::Runtime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme_pref = storage.load_theme_preference();
        apply_peti_theme(theme_pref, Some(window), cx);

        let spaces = storage.list_spaces().unwrap_or_default();
        let active_space_id = storage
            .load_active_space_id()
            .filter(|id| spaces.iter().any(|s| &s.id == id))
            .or_else(|| spaces.first().map(|s| s.id.clone()));

        let drawer_open = storage.load_bool_state("drawer_open", true);
        let inspector_open = storage.load_bool_state("inspector_open", true);
        let transfers_open = storage.load_bool_state("transfers_open", false);
        let check_for_updates = storage.load_bool_state("check_for_updates", true);
        let updates_root = storage
            .db_path()
            .and_then(|p| p.parent())
            .map(|p| p.join("updates"))
            .unwrap_or_else(|| std::env::temp_dir().join("peti-updates"));
        let update = new_update_state(updates_root);

        let bookmarks = active_space_id
            .as_deref()
            .and_then(|id| storage.list_bookmarks(id).ok())
            .unwrap_or_default();

        let (tabs, active_tab_id) = match active_space_id.as_deref() {
            Some(sid) => load_or_create_tabs(&storage, sid),
            None => (Vec::new(), None),
        };

        let app_icon = Arc::new(Image::from_bytes(ImageFormat::Png, APP_ICON_PNG.to_vec()));
        let focus_handle = cx.focus_handle();

        let bucket_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter buckets…"));
        let new_bucket_input = cx.new(|cx| InputState::new(window, cx).placeholder("bucket-name"));
        let rename_bookmark_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Bookmark label"));
        let path_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("s3://bucket/prefix/"));
        let object_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter objects…"));
        let new_folder_input = cx.new(|cx| InputState::new(window, cx).placeholder("folder-name"));

        let sub_path = cx.subscribe_in(&path_input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.navigate_from_path_input(window, cx);
            }
        });
        let sub_bucket_filter = cx.subscribe_in(&bucket_filter, window, |this, _, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let _ = this;
                cx.notify();
            }
        });
        let sub_obj_filter = cx.subscribe_in(&object_filter, window, |this, _, ev, _, cx| {
            if matches!(ev, InputEvent::Change) && !this.suppress_filter_sync {
                let val = this.object_filter.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut() {
                    tab.filter_text = val;
                }
                cx.notify();
            }
        });
        let sub_new_bucket =
            cx.subscribe_in(&new_bucket_input, window, |this, _, ev, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.confirm_add_manual_bucket(window, cx);
                }
            });
        let sub_rename_bm =
            cx.subscribe_in(&rename_bookmark_input, window, |this, _, ev, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.confirm_rename_bookmark(cx);
                }
            });
        let sub_new_folder =
            cx.subscribe_in(&new_folder_input, window, |this, _, ev, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.confirm_create_folder(window, cx);
                }
            });

        let transfers = TransferManager::new(storage.clone());
        let last_placement = storage.load_window_placement();

        let mut view = Self {
            storage,
            secrets,
            sessions: SessionCredentialCache::new(),
            transfers,
            rt,
            app_icon,
            focus_handle,
            theme_pref,
            spaces,
            active_space_id,
            view_mode: WorkspaceView::Browser,
            settings_page: SettingsPageState::default(),
            check_for_updates,
            update,
            rail_open: true,
            rail_toggle_gen: 0,
            rail_peek: RailPeekState::default(),
            swipe: SpaceSwipeGesture::default(),
            drawer_open,
            inspector_open,
            transfers_open,
            buckets: Vec::new(),
            bucket_filter,
            new_bucket_open: false,
            new_bucket_input,
            is_loading_buckets: false,
            bookmarks,
            renaming_bookmark_id: None,
            rename_bookmark_input,
            tabs,
            active_tab_id,
            path_input,
            object_filter,
            session_expired_msg: None,
            status_note: None,
            suppress_filter_sync: false,
            new_folder_open: false,
            new_folder_input,
            row_context_menu: None,
            confirm_modal: None,
            confirm_modal_sub: None,
            presign_modal: None,
            move_modal: None,
            move_modal_sub: None,
            palette: None,
            palette_sub: None,
            space_modal: None,
            space_modal_paste_sub: None,
            last_placement,
            inspector: InspectorState::default(),
            transfer_snapshot: Vec::new(),
            transfer_polling: false,
            _subs: vec![
                sub_path,
                sub_bucket_filter,
                sub_obj_filter,
                sub_new_bucket,
                sub_rename_bm,
                sub_new_folder,
            ],
        };

        view.sync_inputs_from_active_tab(window, cx);
        if view.active_space_id.is_some() {
            view.refresh_buckets(cx);
            if view.active_tab().and_then(|t| t.bucket.as_ref()).is_some() {
                let tid = view.active_tab_id.clone();
                if let Some(id) = tid {
                    view.refresh_objects_for_tab(&id, cx);
                }
            }
        }
        view.run_launch_update_check(cx);
        view
    }

    fn active_space(&self) -> Option<&Space> {
        let id = self.active_space_id.as_deref()?;
        self.spaces.iter().find(|s| s.id == id)
    }

    fn active_space_color(&self) -> &str {
        self.active_space()
            .map(|s| s.color.as_str())
            .unwrap_or("#3B82F6")
    }

    fn active_tab(&self) -> Option<&TabState> {
        let id = self.active_tab_id.as_deref()?;
        self.tabs.iter().find(|t| t.id == id)
    }

    fn active_tab_mut(&mut self) -> Option<&mut TabState> {
        let id = self.active_tab_id.as_deref()?.to_string();
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn tab_by_id_mut(&mut self, id: &str) -> Option<&mut TabState> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn selected_bucket(&self) -> Option<String> {
        self.active_tab().and_then(|t| t.bucket.clone())
    }

    fn current_prefix(&self) -> String {
        self.active_tab()
            .map(|t| t.prefix.clone())
            .unwrap_or_default()
    }

    fn current_s3_uri(&self) -> String {
        match self.selected_bucket() {
            Some(bucket) => S3Uri {
                bucket,
                key: self.current_prefix(),
            }
            .format_uri(),
            None => String::new(),
        }
    }

    pub(crate) fn persist_tabs(&self) {
        let Some(space_id) = self.active_space_id.as_deref() else {
            return;
        };
        let active_id = self.active_tab_id.as_deref();
        let records: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, t)| t.to_browse_tab(ix as i64, active_id == Some(t.id.as_str())))
            .collect();
        let _ = self.storage.save_tabs_for_space(space_id, &records);
    }

    fn sync_inputs_from_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let uri = self.current_s3_uri();
        let filter = self
            .active_tab()
            .map(|t| t.filter_text.clone())
            .unwrap_or_default();
        self.path_input
            .update(cx, |s, cx| s.set_value(uri, window, cx));
        self.suppress_filter_sync = true;
        self.object_filter
            .update(cx, |s, cx| s.set_value(filter, window, cx));
        self.suppress_filter_sync = false;
    }

    fn create_tab(
        &mut self,
        bucket: Option<String>,
        prefix: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space_id) = self.active_space_id.clone() else {
            return;
        };
        let tab = TabState::new(space_id, bucket.clone(), prefix);
        let new_id = tab.id.clone();
        self.tabs.push(tab);
        self.active_tab_id = Some(new_id.clone());
        self.row_context_menu = None;
        self.inspector = InspectorState::default();
        self.sync_inputs_from_active_tab(window, cx);
        self.persist_tabs();
        if bucket.is_some() {
            self.refresh_objects_for_tab(&new_id, cx);
        }
        cx.notify();
    }

    fn switch_to_tab(&mut self, tab_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_tab_id.as_deref() == Some(tab_id.as_str()) {
            return;
        }
        if !self.tabs.iter().any(|t| t.id == tab_id) {
            return;
        }
        self.active_tab_id = Some(tab_id.clone());
        self.row_context_menu = None;
        self.inspector = InspectorState::default();
        self.sync_inputs_from_active_tab(window, cx);
        if let Some(sid) = self.active_space_id.as_deref() {
            let _ = self.storage.set_active_tab(sid, &tab_id);
        }
        let needs_load = self
            .active_tab()
            .is_some_and(|t| t.bucket.is_some() && t.entries.is_empty() && !t.is_loading);
        if needs_load {
            self.refresh_objects_for_tab(&tab_id, cx);
        }
        cx.notify();
    }

    fn close_tab(&mut self, tab_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() <= 1 {
            return;
        }
        let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        self.tabs.remove(pos);
        if self.active_tab_id.as_deref() == Some(tab_id.as_str()) {
            let next_pos = pos.min(self.tabs.len() - 1);
            let next_id = self.tabs[next_pos].id.clone();
            self.active_tab_id = Some(next_id.clone());
            self.inspector = InspectorState::default();
            self.sync_inputs_from_active_tab(window, cx);
            let needs_load = self
                .active_tab()
                .is_some_and(|t| t.bucket.is_some() && t.entries.is_empty() && !t.is_loading);
            if needs_load {
                self.refresh_objects_for_tab(&next_id, cx);
            }
        }
        self.row_context_menu = None;
        self.persist_tabs();
        cx.notify();
    }

    fn cycle_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() <= 1 {
            return;
        }
        let cur = self
            .active_tab_id
            .as_deref()
            .and_then(|id| self.tabs.iter().position(|t| t.id == id))
            .unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(self.tabs.len() as isize) as usize;
        let next_id = self.tabs[next].id.clone();
        self.switch_to_tab(next_id, window, cx);
    }

    pub(crate) fn set_theme(
        &mut self,
        pref: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.theme_pref = pref;
        let _ = self.storage.save_theme_preference(pref);
        apply_peti_theme(pref, Some(window), cx);
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.view_mode = WorkspaceView::Browser;
        cx.notify();
    }

    pub(crate) fn copy_text_with_status(
        &mut self,
        text: &str,
        status: &str,
        cx: &mut Context<Self>,
    ) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        self.status_note = Some(status.to_string());
        cx.notify();
    }

    fn toggle_rail(&mut self, cx: &mut Context<Self>) {
        if self.spaces.is_empty() {
            return;
        }
        self.rail_open = !self.rail_open;
        self.rail_toggle_gen = self.rail_toggle_gen.wrapping_add(1);
        if self.rail_open {
            self.rail_peek.reset_for_docked();
        } else {
            self.rail_peek.on_rail_hidden(Instant::now());
        }
        cx.notify();
    }

    fn toggle_drawer(&mut self, cx: &mut Context<Self>) {
        self.drawer_open = !self.drawer_open;
        let _ = self
            .storage
            .save_bool_state("drawer_open", self.drawer_open);
        cx.notify();
    }

    fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector_open = !self.inspector_open;
        let _ = self
            .storage
            .save_bool_state("inspector_open", self.inspector_open);
        cx.notify();
    }

    fn toggle_transfers(&mut self, cx: &mut Context<Self>) {
        self.transfers_open = !self.transfers_open;
        let _ = self
            .storage
            .save_bool_state("transfers_open", self.transfers_open);
        cx.notify();
    }

    fn select_space(&mut self, space_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.persist_tabs();
        self.active_space_id = Some(space_id.clone());
        self.view_mode = WorkspaceView::Browser;
        let _ = self.storage.save_active_space_id(Some(&space_id));
        self.bookmarks = self.storage.list_bookmarks(&space_id).unwrap_or_default();
        self.renaming_bookmark_id = None;
        self.buckets.clear();
        let (tabs, active_tab_id) = load_or_create_tabs(&self.storage, &space_id);
        self.tabs = tabs;
        self.active_tab_id = active_tab_id;
        self.row_context_menu = None;
        self.inspector = InspectorState::default();
        self.session_expired_msg = None;
        self.sync_inputs_from_active_tab(window, cx);
        self.refresh_buckets(cx);
        if let Some(tid) = self.active_tab_id.clone()
            && self.active_tab().and_then(|t| t.bucket.as_ref()).is_some()
        {
            self.refresh_objects_for_tab(&tid, cx);
        }
        cx.notify();
    }

    fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_command_palette(window, cx);
            return;
        }
        self.row_context_menu = None;
        let state = CommandPaletteState::new(window, cx);
        let sub = cx.subscribe_in(&state.input, window, |this, _, ev, _, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(p) = &mut this.palette
            {
                p.selected_idx = 0;
                cx.notify();
            }
        });
        self.palette = Some(state);
        self.palette_sub = Some(sub);
        cx.notify();
    }

    fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.palette_sub = None;
        restore_root_focus(&self.focus_handle, window, cx);
        cx.notify();
    }

    fn current_palette_items(&self, cx: &App) -> Vec<PaletteItem> {
        let Some(p) = &self.palette else {
            return Vec::new();
        };
        let query = p.input.read(cx).value().to_string();
        let has_selected_file = self.active_tab().is_some_and(|t| {
            t.entries
                .iter()
                .any(|e| !e.is_folder && t.selected_keys.contains(&e.key))
        });
        let snapshot = PaletteSnapshot {
            buckets: self.buckets.clone(),
            selected_bucket: self.selected_bucket(),
            bookmarks: self.bookmarks.clone(),
            spaces: self.spaces.clone(),
            active_space_id: self.active_space_id.clone(),
            has_selected_file,
            has_bucket: self.selected_bucket().is_some(),
            can_close_tab: self.tabs.len() > 1,
        };
        build_palette_items(&snapshot, &query)
    }

    fn execute_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_command_palette(window, cx);
        match action {
            PaletteAction::OpenBucket(b) => {
                self.select_bucket(b, String::new(), window, cx);
            }
            PaletteAction::OpenBookmark { bucket, prefix } => {
                self.select_bucket(bucket, prefix, window, cx);
            }
            PaletteAction::SwitchSpace(sid) => {
                self.select_space(sid, window, cx);
            }
            PaletteAction::UploadFiles => self.upload_files(window, cx),
            PaletteAction::UploadFolder => self.upload_folder(window, cx),
            PaletteAction::NewFolder => {
                self.new_folder_open = true;
                self.new_folder_input
                    .update(cx, |s, cx| s.focus(window, cx));
                cx.notify();
            }
            PaletteAction::NewTab => self.create_tab(None, String::new(), window, cx),
            PaletteAction::CloseTab => {
                if let Some(tid) = self.active_tab_id.clone() {
                    self.close_tab(tid, window, cx);
                }
            }
            PaletteAction::GeneratePresignedUrl => {
                if let Some((bucket, entry)) = self.first_selected_file() {
                    self.open_presign_modal(bucket, entry.key, entry.display_name, cx);
                }
            }
            PaletteAction::Reauthenticate => self.handle_session_reauth(window, cx),
            PaletteAction::ToggleDrawer => self.toggle_drawer(cx),
            PaletteAction::ToggleInspector => self.toggle_inspector(cx),
            PaletteAction::ToggleTransfers => self.toggle_transfers(cx),
            PaletteAction::OpenSettings => {
                self.view_mode = WorkspaceView::Settings;
                cx.notify();
            }
        }
    }

    fn handle_root_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = ev.keystroke.key.as_str();
        let mods = &ev.keystroke.modifiers;

        if mods.control && key.eq_ignore_ascii_case("k") {
            self.open_command_palette(window, cx);
            cx.stop_propagation();
            return;
        }
        if mods.control && key.eq_ignore_ascii_case("t") {
            self.create_tab(None, String::new(), window, cx);
            cx.stop_propagation();
            return;
        }
        if mods.control && key.eq_ignore_ascii_case("w") {
            if let Some(tid) = self.active_tab_id.clone() {
                self.close_tab(tid, window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if mods.control && key == "tab" {
            self.cycle_tab(if mods.shift { -1 } else { 1 }, window, cx);
            cx.stop_propagation();
            return;
        }
        if mods.control
            && key.eq_ignore_ascii_case("a")
            && self.palette.is_none()
            && self.space_modal.is_none()
            && self.confirm_modal.is_none()
            && self.move_modal.is_none()
        {
            let visible_keys: HashSet<String> = self
                .filtered_sorted_entries(cx)
                .into_iter()
                .map(|e| e.key)
                .collect();
            if let Some(tab) = self.active_tab_mut() {
                tab.selected_keys = visible_keys;
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.row_context_menu.is_some() {
            self.row_context_menu = None;
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn request_confirmation(
        &mut self,
        action: MutationAction,
        kind: PendingConfirmationKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.active_space() else {
            return;
        };
        let conf = ProtectedConfirmation::for_space(space, action);
        let modal = ConfirmModalState::new(conf, kind, window, cx);
        let sub = cx.subscribe_in(&modal.input, window, |this, _, ev, window, cx| match ev {
            InputEvent::Change => {
                if let Some(m) = &mut this.confirm_modal {
                    m.error = None;
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                this.execute_confirm_modal(window, cx);
            }
            _ => {}
        });
        self.confirm_modal = Some(modal);
        self.confirm_modal_sub = Some(sub);
        cx.notify();
    }

    fn handle_confirm_modal_action(
        &mut self,
        action: ConfirmModalAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            ConfirmModalAction::Cancel => {
                self.confirm_modal = None;
                self.confirm_modal_sub = None;
                restore_root_focus(&self.focus_handle, window, cx);
                cx.notify();
            }
            ConfirmModalAction::Confirm => self.execute_confirm_modal(window, cx),
        }
    }

    fn execute_confirm_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.confirm_modal.as_mut() else {
            return;
        };
        let typed = modal.input.read(cx).value().to_string();
        if !modal.confirmation.validate(&typed) {
            modal.error = Some(format!(
                "Please type \"{}\" exactly to confirm.",
                modal.confirmation.expected_phrase()
            ));
            cx.notify();
            return;
        }
        let kind = modal.kind.clone();
        self.confirm_modal = None;
        self.confirm_modal_sub = None;
        restore_root_focus(&self.focus_handle, window, cx);

        match kind {
            PendingConfirmationKind::Delete { keys } => self.execute_delete_keys(keys, cx),
            PendingConfirmationKind::OverwriteUpload { targets, .. } => {
                self.enqueue_upload_targets(targets, cx);
            }
            PendingConfirmationKind::Move {
                src_bucket,
                src_key,
                dst_bucket,
                dst_key,
            } => self.execute_move_object(src_bucket, src_key, dst_bucket, dst_key, cx),
            PendingConfirmationKind::RestoreVersion {
                bucket,
                key,
                version_id,
            } => self.execute_restore_version(bucket, key, version_id, cx),
        }
    }

    fn open_presign_modal(
        &mut self,
        bucket: String,
        key: String,
        display_name: String,
        cx: &mut Context<Self>,
    ) {
        let ttl = PresignTtl::Hours1;
        self.presign_modal = Some(PresignModalState::new(
            bucket.clone(),
            key.clone(),
            display_name,
            ttl,
        ));
        cx.notify();
        self.generate_presign_for_modal(bucket, key, ttl, cx);
    }

    fn generate_presign_for_modal(
        &mut self,
        bucket: String,
        key: String,
        ttl: PresignTtl,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let rt = self.rt.clone();
        let expected_key = key.clone();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let client = build_s3_client(&space, secrets.as_ref(), &sessions).await?;
                    presign_get_url(&client, &bucket, &key, ttl).await
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some(m) = &mut view.presign_modal
                    && m.key == expected_key
                    && m.ttl == ttl
                {
                    m.is_loading = false;
                    match res {
                        Ok(Ok(url)) => {
                            m.generated_url = Some(url);
                            m.error = None;
                        }
                        Ok(Err(e)) => {
                            if e.is_session_expired() {
                                view.session_expired_msg = Some(e.to_string());
                            }
                            m.error = Some(e.to_string());
                        }
                        Err(e) => m.error = Some(e.to_string()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_presign_modal_action(&mut self, action: PresignModalAction, cx: &mut Context<Self>) {
        match action {
            PresignModalAction::Dismiss => {
                self.presign_modal = None;
                cx.notify();
            }
            PresignModalAction::SelectTtl(ttl) => {
                let target = self.presign_modal.as_mut().map(|m| {
                    m.ttl = ttl;
                    m.is_loading = true;
                    m.generated_url = None;
                    m.error = None;
                    m.copied = false;
                    (m.bucket.clone(), m.key.clone())
                });
                if let Some((bucket, key)) = target {
                    cx.notify();
                    self.generate_presign_for_modal(bucket, key, ttl, cx);
                }
            }
            PresignModalAction::CopyUrl => {
                if let Some(m) = &mut self.presign_modal
                    && let Some(url) = m.generated_url.clone()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                    m.copied = true;
                    self.status_note = Some("Copied presigned URL.".to_string());
                    cx.notify();
                }
            }
            PresignModalAction::CopyHttpsUrl => {
                if let Some(m) = &self.presign_modal
                    && let Some(space) = self.active_space()
                {
                    let url = object_https_url(space, &m.bucket, &m.key);
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                    self.status_note = Some("Copied HTTPS URL.".to_string());
                    cx.notify();
                }
            }
        }
    }

    fn open_move_modal(
        &mut self,
        src_bucket: String,
        src_key: String,
        display_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active_id = self.active_tab_id.as_deref();
        let quick_destinations: Vec<(String, String, String)> = self
            .tabs
            .iter()
            .filter(|t| Some(t.id.as_str()) != active_id)
            .filter_map(|t| {
                let b = t.bucket.clone()?;
                let label = format!("s3://{}/{}", b, t.prefix);
                Some((label, b, t.prefix.clone()))
            })
            .collect();
        let modal = MoveModalState::new(
            src_bucket,
            src_key,
            display_name,
            quick_destinations,
            window,
            cx,
        );
        let sub = cx.subscribe_in(&modal.dst_key_input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.submit_move_modal(window, cx);
            }
        });
        self.move_modal = Some(modal);
        self.move_modal_sub = Some(sub);
        cx.notify();
    }

    fn handle_move_modal_action(
        &mut self,
        action: MoveModalAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            MoveModalAction::Dismiss => {
                self.move_modal = None;
                self.move_modal_sub = None;
                restore_root_focus(&self.focus_handle, window, cx);
                cx.notify();
            }
            MoveModalAction::ApplyDestination(bucket, key) => {
                if let Some(m) = &mut self.move_modal {
                    m.dst_bucket_input
                        .update(cx, |s, cx| s.set_value(bucket, window, cx));
                    m.dst_key_input
                        .update(cx, |s, cx| s.set_value(key, window, cx));
                    m.error = None;
                    cx.notify();
                }
            }
            MoveModalAction::Submit => self.submit_move_modal(window, cx),
        }
    }

    fn submit_move_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.move_modal.as_mut() else {
            return;
        };
        let dst_bucket = m.dst_bucket_input.read(cx).value().trim().to_string();
        let dst_key = m
            .dst_key_input
            .read(cx)
            .value()
            .trim()
            .trim_start_matches('/')
            .to_string();
        if dst_bucket.is_empty() || dst_key.is_empty() {
            m.error = Some("Destination bucket and key are required.".to_string());
            cx.notify();
            return;
        }
        if dst_bucket == m.src_bucket && dst_key == m.src_key {
            m.error = Some("Destination must differ from source.".to_string());
            cx.notify();
            return;
        }
        let src_bucket = m.src_bucket.clone();
        let src_key = m.src_key.clone();
        self.move_modal = None;
        self.move_modal_sub = None;

        if self.active_space().is_some_and(|s| s.is_protected) {
            self.request_confirmation(
                MutationAction::Move,
                PendingConfirmationKind::Move {
                    src_bucket,
                    src_key,
                    dst_bucket,
                    dst_key,
                },
                window,
                cx,
            );
        } else {
            self.execute_move_object(src_bucket, src_key, dst_bucket, dst_key, cx);
        }
    }

    fn execute_move_object(
        &mut self,
        src_bucket: String,
        src_key: String,
        dst_bucket: String,
        dst_key: String,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let rt = self.rt.clone();
        self.status_note = Some(format!("Moving {src_key}…"));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let client = build_s3_client(&space, secrets.as_ref(), &sessions).await?;
                    move_object(&client, &src_bucket, &src_key, &dst_bucket, &dst_key).await
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(Ok(())) => {
                        view.status_note = Some("Object moved successfully.".to_string());
                        if let Some(tab) = view.active_tab_mut() {
                            tab.selected_keys.clear();
                        }
                        view.inspector = InspectorState::default();
                        if let Some(tid) = view.active_tab_id.clone() {
                            view.refresh_objects_for_tab(&tid, cx);
                        }
                    }
                    Ok(Err(e)) => {
                        if e.is_session_expired() {
                            view.session_expired_msg = Some(e.to_string());
                        } else if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                    }
                    Err(e) => {
                        if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute_restore_version(
        &mut self,
        bucket: String,
        key: String,
        version_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let rt = self.rt.clone();
        self.status_note = Some("Restoring version…".to_string());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let client = build_s3_client(&space, secrets.as_ref(), &sessions).await?;
                    restore_object_version(&client, &bucket, &key, &version_id).await
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(Ok(())) => {
                        view.status_note = Some("Version restored as latest.".to_string());
                        view.refresh_inspector_metadata(cx);
                        if let Some(tid) = view.active_tab_id.clone() {
                            view.refresh_objects_for_tab(&tid, cx);
                        }
                    }
                    Ok(Err(e)) => {
                        if e.is_session_expired() {
                            view.session_expired_msg = Some(e.to_string());
                        } else if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                    }
                    Err(e) => {
                        if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_space_modal(
        &mut self,
        existing: Option<Space>,
        initial_mode: Option<AuthMode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let has_secret = existing
            .as_ref()
            .and_then(|s| self.secrets.get_secret(&space_secret_key(&s.id)).ok())
            .flatten()
            .is_some();
        let modal = SpaceModalState::new(existing.as_ref(), initial_mode, has_secret, window, cx);
        let paste_sub = cx.subscribe_in(&modal.paste_input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(m) = &mut this.space_modal
            {
                m.refresh_parsed_paste(window, cx);
                cx.notify();
            }
        });
        self.space_modal = Some(modal);
        self.space_modal_paste_sub = Some(paste_sub);
        cx.notify();
    }

    fn handle_session_reauth(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        match &space.auth_config {
            AuthConfig::AwsSso { .. } => {
                self.open_space_modal(Some(space), Some(AuthMode::AwsSso), window, cx);
                self.handle_space_modal_action(SpaceModalAction::StartSsoSignIn, window, cx);
            }
            AuthConfig::AwsProfile {
                refresh_command: Some(cmd),
                ..
            } if !cmd.trim().is_empty() => {
                let cmd = cmd.clone();
                self.status_note = Some("Running refresh command…".to_string());
                cx.notify();
                let rt = self.rt.clone();
                cx.spawn(async move |this, cx| {
                    let result = rt
                        .spawn_blocking(move || run_refresh_command(&cmd))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r.map_err(|e| e.to_string()));
                    let _ = this.update(cx, |view, cx| {
                        match result {
                            Ok(out) if out.success => {
                                view.session_expired_msg = None;
                                view.status_note = Some("Credentials refreshed.".to_string());
                                view.refresh_buckets(cx);
                            }
                            Ok(out) => {
                                if let Some(tab) = view.active_tab_mut() {
                                    tab.last_error = Some(format!(
                                        "Refresh command failed (exit {:?}): {}",
                                        out.exit_code,
                                        out.stderr.trim()
                                    ));
                                }
                            }
                            Err(e) => {
                                if let Some(tab) = view.active_tab_mut() {
                                    tab.last_error = Some(e);
                                }
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            AuthConfig::AwsProfile { .. } => {
                self.open_space_modal(Some(space), Some(AuthMode::AwsProfile), window, cx);
            }
            AuthConfig::TempCredentials { .. } => {
                self.open_space_modal(Some(space), Some(AuthMode::TempCredentials), window, cx);
            }
            AuthConfig::StaticKey { .. } => {
                self.open_space_modal(Some(space), Some(AuthMode::StaticKey), window, cx);
            }
        }
    }

    fn handle_space_modal_action(
        &mut self,
        action: SpaceModalAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            SpaceModalAction::Dismiss => {
                if let Some(m) = self.space_modal.take() {
                    m.cancel_sso_if_polling();
                }
                self.space_modal_paste_sub = None;
                cx.notify();
            }
            SpaceModalAction::SelectColor(hex) => {
                if let Some(m) = &mut self.space_modal {
                    m.color = hex;
                    cx.notify();
                }
            }
            SpaceModalAction::SelectIcon(icon) => {
                if let Some(m) = &mut self.space_modal {
                    m.icon = icon;
                    cx.notify();
                }
            }
            SpaceModalAction::ToggleProtected => {
                if let Some(m) = &mut self.space_modal {
                    m.is_protected = !m.is_protected;
                    cx.notify();
                }
            }
            SpaceModalAction::SelectAuthMode(mode) => {
                if let Some(m) = &mut self.space_modal {
                    m.auth_mode = mode;
                    m.error = None;
                    cx.notify();
                }
            }
            SpaceModalAction::SelectProfile(name) => {
                if let Some(m) = &mut self.space_modal {
                    m.profile_name_input
                        .update(cx, |s, cx| s.set_value(name.clone(), window, cx));
                    if let Some(prof) = m.discovered_profiles.iter().find(|p| p.name == name)
                        && let Some(reg) = &prof.region
                    {
                        m.profile_region_input
                            .update(cx, |s, cx| s.set_value(reg.clone(), window, cx));
                    }
                    cx.notify();
                }
            }
            SpaceModalAction::RunRefreshCommand => {
                let Some(m) = &mut self.space_modal else {
                    return;
                };
                let cmd = m.profile_refresh_cmd_input.read(cx).value().to_string();
                if cmd.trim().is_empty() {
                    m.error = Some("Enter a refresh command first.".to_string());
                    cx.notify();
                    return;
                }
                m.refresh_running = true;
                m.refresh_output = None;
                m.error = None;
                cx.notify();

                let rt = self.rt.clone();
                cx.spawn(async move |this, cx| {
                    let res = rt
                        .spawn_blocking(move || run_refresh_command(&cmd))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r.map_err(|e| e.to_string()));
                    let _ = this.update(cx, |view, cx| {
                        if let Some(m) = &mut view.space_modal {
                            m.refresh_running = false;
                            m.refresh_output = Some(res);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            SpaceModalAction::ParsePasteNow => {
                if let Some(m) = &mut self.space_modal {
                    m.refresh_parsed_paste(window, cx);
                    cx.notify();
                }
            }
            SpaceModalAction::TogglePastePathStyle => {
                if let Some(m) = &mut self.space_modal {
                    m.paste_force_path_style = !m.paste_force_path_style;
                    cx.notify();
                }
            }
            SpaceModalAction::ApplyPreset(preset_id) => {
                if let Some(m) = &mut self.space_modal
                    && let Some(preset) = find_preset(preset_id)
                {
                    m.static_preset = Some(preset.id.to_string());
                    m.static_region_input.update(cx, |s, cx| {
                        s.set_value(preset.default_region.to_string(), window, cx)
                    });
                    m.static_endpoint_input.update(cx, |s, cx| {
                        s.set_value(preset.endpoint_template.to_string(), window, cx)
                    });
                    m.static_force_path_style = preset.force_path_style;
                    cx.notify();
                }
            }
            SpaceModalAction::ToggleStaticPathStyle => {
                if let Some(m) = &mut self.space_modal {
                    m.static_force_path_style = !m.static_force_path_style;
                    cx.notify();
                }
            }
            SpaceModalAction::OpenSsoUrl(url) => {
                let _ = open_browser_url(&url);
            }
            SpaceModalAction::CancelSsoSignIn => {
                if let Some(m) = &mut self.space_modal {
                    m.cancel_sso_if_polling();
                    m.sso_flow = SsoFlowStatus::Idle;
                    cx.notify();
                }
            }
            SpaceModalAction::StartSsoSignIn => {
                let Some(m) = &mut self.space_modal else {
                    return;
                };
                let start_url = m.sso_start_url_input.read(cx).value().trim().to_string();
                let sso_region = m.sso_region_input.read(cx).value().trim().to_string();
                if start_url.is_empty() || sso_region.is_empty() {
                    m.error = Some("SSO Start URL and SSO Region are required.".to_string());
                    cx.notify();
                    return;
                }
                m.cancel_sso_if_polling();
                m.error = None;
                m.sso_flow = SsoFlowStatus::Starting;
                cx.notify();

                let rt = self.rt.clone();
                let cancel = Arc::new(AtomicBool::new(false));
                let cancel_poll = cancel.clone();

                cx.spawn(async move |this, cx| {
                    let start_res = rt
                        .spawn(async move { start_device_auth(&start_url, &sso_region).await })
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r.map_err(|e| e.to_string()));

                    let start = match start_res {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = this.update(cx, |view, cx| {
                                if let Some(m) = &mut view.space_modal {
                                    m.sso_flow = SsoFlowStatus::Failed(e);
                                }
                                cx.notify();
                            });
                            return;
                        }
                    };

                    let _ = open_browser_url(&start.verification_uri_complete);
                    let start_for_poll = start.clone();

                    let _ = this.update(cx, |view, cx| {
                        if let Some(m) = &mut view.space_modal {
                            m.sso_flow = SsoFlowStatus::Polling {
                                start,
                                cancel: cancel.clone(),
                            };
                        }
                        cx.notify();
                    });

                    let region_for_accounts = start_for_poll.sso_region.clone();
                    let token_res = rt
                        .spawn(async move {
                            let cache =
                                poll_device_auth_token(&start_for_poll, &cancel_poll).await?;
                            let accounts =
                                list_sso_accounts(&region_for_accounts, &cache.access_token)
                                    .await?;
                            Ok::<_, peti_core::auth::AuthError>((cache.access_token, accounts))
                        })
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r.map_err(|e| e.to_string()));

                    let _ = this.update(cx, |view, cx| {
                        if let Some(m) = &mut view.space_modal {
                            match token_res {
                                Ok((access_token, accounts)) => {
                                    m.sso_flow = SsoFlowStatus::Authenticated {
                                        access_token,
                                        accounts,
                                        roles: Vec::new(),
                                        loading_roles: false,
                                    };
                                    view.session_expired_msg = None;
                                }
                                Err(e) => {
                                    m.sso_flow = SsoFlowStatus::Failed(e);
                                }
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            SpaceModalAction::SelectSsoAccount(account_id, account_name) => {
                let Some(m) = &mut self.space_modal else {
                    return;
                };
                m.sso_selected_account_id = account_id.clone();
                m.sso_selected_account_name = account_name;
                m.sso_selected_role_name.clear();
                let sso_region = m.sso_region_input.read(cx).value().trim().to_string();
                let access_token = match &mut m.sso_flow {
                    SsoFlowStatus::Authenticated {
                        access_token,
                        roles,
                        loading_roles,
                        ..
                    } => {
                        roles.clear();
                        *loading_roles = true;
                        access_token.clone()
                    }
                    _ => return,
                };
                cx.notify();

                let rt = self.rt.clone();
                cx.spawn(async move |this, cx| {
                    let res = rt
                        .spawn(async move {
                            list_sso_account_roles(&sso_region, &access_token, &account_id).await
                        })
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r.map_err(|e| e.to_string()));
                    let _ = this.update(cx, |view, cx| {
                        if let Some(m) = &mut view.space_modal
                            && let SsoFlowStatus::Authenticated {
                                roles,
                                loading_roles,
                                ..
                            } = &mut m.sso_flow
                        {
                            *loading_roles = false;
                            match res {
                                Ok(list) => *roles = list,
                                Err(e) => m.error = Some(e),
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            SpaceModalAction::SelectSsoRole(role_name) => {
                if let Some(m) = &mut self.space_modal {
                    m.sso_selected_role_name = role_name;
                    cx.notify();
                }
            }
            SpaceModalAction::Delete => {
                let Some(id) = self
                    .space_modal
                    .as_ref()
                    .and_then(|m| m.editing_space_id.clone())
                else {
                    return;
                };
                if let Some(m) = self.space_modal.take() {
                    m.cancel_sso_if_polling();
                }
                self.space_modal_paste_sub = None;
                let _ = self.secrets.delete_secret(&space_secret_key(&id));
                self.sessions.remove(&id);
                let _ = self.storage.delete_space(&id);
                self.spaces = self.storage.list_spaces().unwrap_or_default();
                if self.active_space_id.as_deref() == Some(id.as_str()) {
                    let next = self.spaces.first().map(|s| s.id.clone());
                    self.active_space_id = next.clone();
                    let _ = self.storage.save_active_space_id(next.as_deref());
                    self.buckets.clear();
                    self.bookmarks.clear();
                    self.tabs.clear();
                    self.active_tab_id = None;
                    self.inspector = InspectorState::default();
                    if let Some(sid) = next {
                        self.select_space(sid, window, cx);
                    }
                }
                cx.notify();
            }
            SpaceModalAction::Save => {
                self.save_space_modal(window, cx);
            }
        }
    }

    fn save_space_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.space_modal.as_mut() else {
            return;
        };
        let name = m.name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            m.error = Some("Space name is required.".to_string());
            cx.notify();
            return;
        }

        let space_id = m
            .editing_space_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let auth_config = match m.auth_mode {
            AuthMode::AwsSso => {
                let start_url = m.sso_start_url_input.read(cx).value().trim().to_string();
                let sso_region = m.sso_region_input.read(cx).value().trim().to_string();
                let region = m
                    .sso_target_region_input
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                if start_url.is_empty()
                    || sso_region.is_empty()
                    || m.sso_selected_account_id.is_empty()
                    || m.sso_selected_role_name.is_empty()
                {
                    m.error = Some(
                        "Complete SSO sign-in and select both an Account and Role.".to_string(),
                    );
                    cx.notify();
                    return;
                }
                AuthConfig::AwsSso {
                    start_url,
                    sso_region,
                    account_id: m.sso_selected_account_id.clone(),
                    account_name: m.sso_selected_account_name.clone(),
                    role_name: m.sso_selected_role_name.clone(),
                    region: if region.is_empty() {
                        "us-east-1".to_string()
                    } else {
                        region
                    },
                }
            }
            AuthMode::AwsProfile => {
                let profile_name = m.profile_name_input.read(cx).value().trim().to_string();
                if profile_name.is_empty() {
                    m.error = Some("AWS profile name is required.".to_string());
                    cx.notify();
                    return;
                }
                let reg = m.profile_region_input.read(cx).value().trim().to_string();
                let cmd = m
                    .profile_refresh_cmd_input
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                AuthConfig::AwsProfile {
                    profile_name,
                    region_override: (!reg.is_empty()).then_some(reg),
                    refresh_command: (!cmd.is_empty()).then_some(cmd),
                }
            }
            AuthMode::TempCredentials => {
                let raw_paste = m.paste_input.read(cx).value().to_string();
                if !raw_paste.trim().is_empty() {
                    match parse_pasted_credentials(&raw_paste) {
                        Ok(parsed) => {
                            let mut session = parsed.into_session_credentials();
                            let override_reg =
                                m.paste_region_input.read(cx).value().trim().to_string();
                            if !override_reg.is_empty() {
                                session.region = Some(override_reg);
                            }
                            self.sessions.set(&space_id, session);
                        }
                        Err(e) => {
                            m.error = Some(e.to_string());
                            cx.notify();
                            return;
                        }
                    }
                } else if self.sessions.get(&space_id).is_none() {
                    m.error = Some("Paste temporary AWS credentials.".to_string());
                    cx.notify();
                    return;
                }
                let region = m.paste_region_input.read(cx).value().trim().to_string();
                let ep = m.paste_endpoint_input.read(cx).value().trim().to_string();
                AuthConfig::TempCredentials {
                    region: if region.is_empty() {
                        "us-east-1".to_string()
                    } else {
                        region
                    },
                    endpoint_url: (!ep.is_empty()).then_some(ep),
                    force_path_style: m.paste_force_path_style,
                }
            }
            AuthMode::StaticKey => {
                let access_key_id = m
                    .static_access_key_input
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                let secret_key = m.static_secret_key_input.read(cx).value().to_string();
                let region = m.static_region_input.read(cx).value().trim().to_string();
                let ep = m.static_endpoint_input.read(cx).value().trim().to_string();
                if access_key_id.is_empty() {
                    m.error = Some("Access Key ID is required.".to_string());
                    cx.notify();
                    return;
                }
                if !secret_key.is_empty() {
                    if let Err(e) = self
                        .secrets
                        .set_secret(&space_secret_key(&space_id), &secret_key)
                    {
                        m.error = Some(format!("Failed to save secret to Credential Manager: {e}"));
                        cx.notify();
                        return;
                    }
                } else if !m.has_existing_secret {
                    m.error = Some("Secret Access Key is required.".to_string());
                    cx.notify();
                    return;
                }
                AuthConfig::StaticKey {
                    access_key_id,
                    region: if region.is_empty() {
                        "us-east-1".to_string()
                    } else {
                        region
                    },
                    endpoint_url: (!ep.is_empty()).then_some(ep),
                    force_path_style: m.static_force_path_style,
                    provider_preset: m.static_preset.clone(),
                }
            }
        };

        let existing = self.spaces.iter().find(|s| s.id == space_id);
        let manual_buckets = existing
            .map(|s| s.manual_buckets.clone())
            .unwrap_or_default();
        let sort_order = existing
            .map(|s| s.sort_order)
            .unwrap_or(self.spaces.len() as i64);
        let created_at = existing
            .map(|s| s.created_at)
            .unwrap_or_else(chrono::Utc::now);

        let space = Space {
            id: space_id.clone(),
            name,
            color: m.color.clone(),
            icon: Some(m.icon.clone()),
            is_protected: m.is_protected,
            auth_mode: auth_config.mode(),
            auth_config,
            manual_buckets,
            sort_order,
            created_at,
            updated_at: chrono::Utc::now(),
        };

        if let Err(e) = self.storage.upsert_space(&space) {
            m.error = Some(format!("Failed to save Space: {e}"));
            cx.notify();
            return;
        }

        m.cancel_sso_if_polling();
        self.space_modal = None;
        self.space_modal_paste_sub = None;
        self.spaces = self.storage.list_spaces().unwrap_or_default();
        self.select_space(space_id, window, cx);
    }

    fn refresh_buckets(&mut self, cx: &mut Context<Self>) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let manual = space.manual_buckets.clone();
        self.is_loading_buckets = true;
        if let Some(tab) = self.active_tab_mut() {
            tab.last_error = None;
        }
        self.session_expired_msg = None;
        cx.notify();

        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let rt = self.rt.clone();
        let target_space_id = space.id.clone();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let client = build_s3_client(&space, secrets.as_ref(), &sessions).await?;
                    list_buckets(&client).await
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.active_space_id.as_deref() != Some(target_space_id.as_str()) {
                    return;
                }
                view.is_loading_buckets = false;
                let mut combined = manual;
                match res {
                    Ok(Ok(list)) => {
                        for b in list {
                            if !combined.contains(&b.name) {
                                combined.push(b.name);
                            }
                        }
                        view.session_expired_msg = None;
                    }
                    Ok(Err(e)) => {
                        if e.is_session_expired() {
                            view.session_expired_msg = Some(e.to_string());
                        } else if combined.is_empty() {
                            if let Some(tab) = view.active_tab_mut() {
                                tab.last_error = Some(e.to_string());
                            }
                        } else {
                            view.status_note = Some(
                                "ListBuckets unavailable — showing pinned manual buckets."
                                    .to_string(),
                            );
                        }
                    }
                    Err(e) => {
                        if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                    }
                }
                combined.sort();
                combined.dedup();
                view.buckets = combined;
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_add_manual_bucket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.new_bucket_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            return;
        }
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let mut updated = space;
        if !updated.manual_buckets.contains(&raw) {
            updated.manual_buckets.push(raw.clone());
            let _ = self.storage.upsert_space(&updated);
            self.spaces = self.storage.list_spaces().unwrap_or_default();
        }
        if !self.buckets.contains(&raw) {
            self.buckets.push(raw.clone());
            self.buckets.sort();
        }
        self.new_bucket_open = false;
        self.new_bucket_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.select_bucket(raw, String::new(), window, cx);
    }

    fn select_bucket(
        &mut self,
        bucket: String,
        prefix: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab_id = if let Some(tab) = self.active_tab_mut() {
            tab.bucket = Some(bucket);
            tab.prefix = prefix;
            tab.selected_keys.clear();
            tab.selection_anchor = None;
            tab.refresh_title();
            tab.id.clone()
        } else {
            self.create_tab(Some(bucket), prefix, window, cx);
            return;
        };
        self.row_context_menu = None;
        self.inspector = InspectorState::default();
        self.sync_inputs_from_active_tab(window, cx);
        self.persist_tabs();
        self.refresh_objects_for_tab(&tab_id, cx);
    }

    fn navigate_from_path_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.path_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            return;
        }
        match S3Uri::parse(&raw) {
            Ok(uri) => {
                if !self.buckets.contains(&uri.bucket) {
                    self.buckets.push(uri.bucket.clone());
                    self.buckets.sort();
                }
                let prefix = if uri.key.is_empty() || uri.key.ends_with('/') {
                    uri.key
                } else {
                    format!("{}/", uri.key)
                };
                self.select_bucket(uri.bucket, prefix, window, cx);
            }
            Err(e) => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.last_error = Some(e.to_string());
                }
                cx.notify();
            }
        }
    }

    fn refresh_objects_for_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let (bucket, prefix) = {
            let Some(tab) = self.tab_by_id_mut(tab_id) else {
                return;
            };
            let Some(b) = tab.bucket.clone() else {
                return;
            };
            tab.is_loading = true;
            tab.last_error = None;
            (b, tab.prefix.clone())
        };
        cx.notify();

        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let rt = self.rt.clone();
        let expected_tab_id = tab_id.to_string();
        let expected_bucket = bucket.clone();
        let expected_prefix = prefix.clone();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let client = build_s3_client(&space, secrets.as_ref(), &sessions).await?;
                    let mut all_entries = Vec::new();
                    let mut token: Option<String> = None;
                    for _ in 0..10 {
                        let page =
                            list_objects_v2(&client, &bucket, &prefix, token.as_deref()).await?;
                        all_entries.extend(page.entries);
                        if page.is_truncated {
                            token = page.next_continuation_token;
                            if token.is_none() {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                    Ok::<_, peti_core::s3::S3Error>(all_entries)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let Some(tab) = view.tab_by_id_mut(&expected_tab_id) else {
                    return;
                };
                if tab.bucket.as_deref() != Some(expected_bucket.as_str())
                    || tab.prefix != expected_prefix
                {
                    return;
                }
                tab.is_loading = false;
                match res {
                    Ok(Ok(entries)) => {
                        tab.entries = entries;
                        view.session_expired_msg = None;
                    }
                    Ok(Err(e)) => {
                        if e.is_session_expired() {
                            view.session_expired_msg = Some(e.to_string());
                        } else {
                            tab.last_error = Some(e.to_string());
                        }
                    }
                    Err(e) => tab.last_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn filtered_sorted_entries(&self, cx: &App) -> Vec<ObjectEntry> {
        let _ = cx;
        let Some(tab) = self.active_tab() else {
            return Vec::new();
        };
        let query = tab.filter_text.trim().to_ascii_lowercase();
        let mut out: Vec<ObjectEntry> = tab
            .entries
            .iter()
            .filter(|e| query.is_empty() || e.display_name.to_ascii_lowercase().contains(&query))
            .cloned()
            .collect();

        let sort_col = tab.sort_col;
        let sort_asc = tab.sort_asc;
        out.sort_by(|a, b| {
            match (a.is_folder, b.is_folder) {
                (true, false) => return std::cmp::Ordering::Less,
                (false, true) => return std::cmp::Ordering::Greater,
                _ => {}
            }
            let ord = match sort_col {
                SortColumn::Name => a
                    .display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase()),
                SortColumn::Size => a.size_bytes.cmp(&b.size_bytes),
                SortColumn::Modified => a.last_modified.cmp(&b.last_modified),
                SortColumn::StorageClass => a.storage_class.cmp(&b.storage_class),
            };
            if sort_asc { ord } else { ord.reverse() }
        });
        out
    }

    fn toggle_sort(&mut self, col: SortColumn, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            if tab.sort_col == col {
                tab.sort_asc = !tab.sort_asc;
            } else {
                tab.sort_col = col;
                tab.sort_asc = true;
            }
        }
        cx.notify();
    }

    fn pin_bookmark(&mut self, bucket: String, prefix: String, cx: &mut Context<Self>) {
        let Some(space_id) = self.active_space_id.clone() else {
            return;
        };
        let label = if prefix.is_empty() {
            bucket.clone()
        } else {
            prefix
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(&bucket)
                .to_string()
        };
        let bookmark = Bookmark {
            id: Uuid::new_v4().to_string(),
            space_id: space_id.clone(),
            label,
            bucket,
            prefix,
            sort_order: self.bookmarks.len() as i64,
            created_at: chrono::Utc::now(),
        };
        let _ = self.storage.upsert_bookmark(&bookmark);
        self.bookmarks = self.storage.list_bookmarks(&space_id).unwrap_or_default();
        self.status_note = Some("Pinned to Bookmarks.".to_string());
        cx.notify();
    }

    fn start_rename_bookmark(&mut self, bm: Bookmark, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming_bookmark_id = Some(bm.id);
        self.rename_bookmark_input.update(cx, |s, cx| {
            s.set_value(bm.label, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    fn confirm_rename_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.renaming_bookmark_id.take() else {
            return;
        };
        let new_label = self
            .rename_bookmark_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if !new_label.is_empty() {
            let _ = self.storage.rename_bookmark(&id, &new_label);
            if let Some(sid) = self.active_space_id.as_deref() {
                self.bookmarks = self.storage.list_bookmarks(sid).unwrap_or_default();
            }
            self.status_note = Some("Bookmark renamed.".to_string());
        }
        cx.notify();
    }

    fn confirm_create_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .new_folder_input
            .read(cx)
            .value()
            .trim()
            .trim_matches('/')
            .to_string();
        if name.is_empty() {
            return;
        }
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let Some(bucket) = self.selected_bucket() else {
            return;
        };
        let folder_key = format!("{}{name}/", self.current_prefix());
        self.new_folder_open = false;
        self.new_folder_input
            .update(cx, |s, cx| s.set_value("", window, cx));

        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let rt = self.rt.clone();
        let tab_id = self.active_tab_id.clone();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let client = build_s3_client(&space, secrets.as_ref(), &sessions).await?;
                    create_folder(&client, &bucket, &folder_key).await
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(Ok(())) => {
                        if let Some(tid) = tab_id {
                            view.refresh_objects_for_tab(&tid, cx);
                        }
                    }
                    Ok(Err(e)) => {
                        if e.is_session_expired() {
                            view.session_expired_msg = Some(e.to_string());
                        } else if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                    }
                    Err(e) => {
                        if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn upload_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_bucket().is_none() {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Upload files to S3".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let _ = this.update_in(cx, |view, window, cx| {
                view.handle_local_paths_for_upload(paths, window, cx);
            });
        })
        .detach();
    }

    fn upload_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_bucket().is_none() {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Upload folder(s) to S3".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let _ = this.update_in(cx, |view, window, cx| {
                view.handle_local_paths_for_upload(paths, window, cx);
            });
        })
        .detach();
    }

    fn handle_local_paths_for_upload(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.active_space() else {
            return;
        };
        let Some(tab) = self.active_tab() else {
            return;
        };
        if tab.bucket.is_none() {
            self.status_note = Some("Select a bucket before uploading.".to_string());
            cx.notify();
            return;
        }
        let prefix = tab.prefix.clone();
        let existing_keys: HashSet<String> = tab.entries.iter().map(|e| e.key.clone()).collect();
        let targets = match collect_upload_targets(&paths, &prefix) {
            Ok(t) => t,
            Err(e) => {
                if let Some(t) = self.active_tab_mut() {
                    t.last_error = Some(format!("Failed to read dropped files: {e}"));
                }
                cx.notify();
                return;
            }
        };
        if targets.is_empty() {
            return;
        }
        let colliding: Vec<String> = targets
            .iter()
            .filter(|(_, key)| existing_keys.contains(key))
            .map(|(_, key)| key.clone())
            .collect();

        if space.is_protected && !colliding.is_empty() {
            self.request_confirmation(
                MutationAction::Overwrite,
                PendingConfirmationKind::OverwriteUpload {
                    targets,
                    colliding_keys: colliding,
                },
                window,
                cx,
            );
        } else {
            self.enqueue_upload_targets(targets, cx);
        }
    }

    fn enqueue_upload_targets(&mut self, targets: Vec<(PathBuf, String)>, cx: &mut Context<Self>) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let Some(bucket) = self.selected_bucket() else {
            return;
        };
        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let transfers = self.transfers.clone();
        let rt = self.rt.clone();

        cx.spawn(async move |this, cx| {
            let client_res = rt
                .spawn({
                    let space = space.clone();
                    async move { build_s3_client(&space, secrets.as_ref(), &sessions).await }
                })
                .await;

            let client = match client_res {
                Ok(Ok(c)) => c,
                Ok(Err(e)) => {
                    let _ = this.update(cx, |view, cx| {
                        if e.is_session_expired() {
                            view.session_expired_msg = Some(e.to_string());
                        } else if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                        cx.notify();
                    });
                    return;
                }
                Err(e) => {
                    let _ = this.update(cx, |view, cx| {
                        if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                        cx.notify();
                    });
                    return;
                }
            };

            let handle = rt.handle().clone();
            let count = targets.len();
            for (path, key) in targets {
                transfers.enqueue_upload(
                    &handle,
                    client.clone(),
                    space.id.clone(),
                    bucket.clone(),
                    key,
                    path,
                );
            }

            let _ = this.update(cx, |view, cx| {
                view.transfers_open = true;
                view.status_note = Some(format!("Queued {count} upload(s)."));
                view.transfer_snapshot = view.transfers.list_transfers();
                view.ensure_transfer_polling(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn first_selected_file(&self) -> Option<(String, ObjectEntry)> {
        let tab = self.active_tab()?;
        let bucket = tab.bucket.clone()?;
        let entry = tab
            .entries
            .iter()
            .find(|e| !e.is_folder && tab.selected_keys.contains(&e.key))
            .cloned()?;
        Some((bucket, entry))
    }

    fn download_selected(&mut self, cx: &mut Context<Self>) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(bucket) = tab.bucket.clone() else {
            return;
        };
        let targets: Vec<ObjectEntry> = tab
            .entries
            .iter()
            .filter(|e| !e.is_folder && tab.selected_keys.contains(&e.key))
            .cloned()
            .collect();
        if targets.is_empty() {
            return;
        }
        self.download_entries(space, bucket, targets, cx);
    }

    fn download_entries(
        &mut self,
        space: Space,
        bucket: String,
        targets: Vec<ObjectEntry>,
        cx: &mut Context<Self>,
    ) {
        let default_dir = std::env::var_os("USERPROFILE")
            .map(|p| PathBuf::from(p).join("Downloads"))
            .unwrap_or_else(|| PathBuf::from("."));

        let is_batch = targets.len() > 1;
        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let transfers = self.transfers.clone();
        let rt = self.rt.clone();

        if is_batch {
            let rx = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(
                    format!("Select destination folder for {} files", targets.len()).into(),
                ),
            });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(dirs))) = rx.await else {
                    return;
                };
                let Some(dest_dir) = dirs.into_iter().next() else {
                    return;
                };
                let client_res = rt
                    .spawn({
                        let space = space.clone();
                        async move { build_s3_client(&space, secrets.as_ref(), &sessions).await }
                    })
                    .await;
                let client = match client_res {
                    Ok(Ok(c)) => c,
                    Ok(Err(e)) => {
                        let _ = this.update(cx, |view, cx| {
                            if e.is_session_expired() {
                                view.session_expired_msg = Some(e.to_string());
                            } else if let Some(tab) = view.active_tab_mut() {
                                tab.last_error = Some(e.to_string());
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Err(e) => {
                        let _ = this.update(cx, |view, cx| {
                            if let Some(tab) = view.active_tab_mut() {
                                tab.last_error = Some(e.to_string());
                            }
                            cx.notify();
                        });
                        return;
                    }
                };
                let handle = rt.handle().clone();
                let count = targets.len();
                for entry in targets {
                    let dest = dest_dir.join(&entry.display_name);
                    transfers.enqueue_download_version(
                        &handle,
                        client.clone(),
                        space.id.clone(),
                        bucket.clone(),
                        entry.key,
                        dest,
                        entry.size_bytes,
                        None,
                    );
                }
                let _ = this.update(cx, |view, cx| {
                    view.transfers_open = true;
                    view.status_note = Some(format!("Queued {count} download(s)."));
                    view.transfer_snapshot = view.transfers.list_transfers();
                    view.ensure_transfer_polling(cx);
                    cx.notify();
                });
            })
            .detach();
        } else {
            let first = targets[0].clone();
            let rx = cx.prompt_for_new_path(&default_dir, Some(&first.display_name));
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(dest))) = rx.await else {
                    return;
                };
                let client_res = rt
                    .spawn({
                        let space = space.clone();
                        async move { build_s3_client(&space, secrets.as_ref(), &sessions).await }
                    })
                    .await;
                let client = match client_res {
                    Ok(Ok(c)) => c,
                    Ok(Err(e)) => {
                        let _ = this.update(cx, |view, cx| {
                            if e.is_session_expired() {
                                view.session_expired_msg = Some(e.to_string());
                            } else if let Some(tab) = view.active_tab_mut() {
                                tab.last_error = Some(e.to_string());
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Err(e) => {
                        let _ = this.update(cx, |view, cx| {
                            if let Some(tab) = view.active_tab_mut() {
                                tab.last_error = Some(e.to_string());
                            }
                            cx.notify();
                        });
                        return;
                    }
                };
                let handle = rt.handle().clone();
                transfers.enqueue_download_version(
                    &handle,
                    client,
                    space.id,
                    bucket,
                    first.key,
                    dest,
                    first.size_bytes,
                    None,
                );
                let _ = this.update(cx, |view, cx| {
                    view.transfers_open = true;
                    view.transfer_snapshot = view.transfers.list_transfers();
                    view.ensure_transfer_polling(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn download_object_version(
        &mut self,
        bucket: String,
        key: String,
        display_name: String,
        version_id: String,
        size_bytes: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let default_dir = std::env::var_os("USERPROFILE")
            .map(|p| PathBuf::from(p).join("Downloads"))
            .unwrap_or_else(|| PathBuf::from("."));
        let short_vid: String = version_id.chars().take(8).collect();
        let suggested = match display_name.rsplit_once('.') {
            Some((stem, ext)) => format!("{stem}.{short_vid}.{ext}"),
            None => format!("{display_name}.{short_vid}"),
        };
        let rx = cx.prompt_for_new_path(&default_dir, Some(&suggested));
        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let transfers = self.transfers.clone();
        let rt = self.rt.clone();

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest))) = rx.await else {
                return;
            };
            let client_res = rt
                .spawn({
                    let space = space.clone();
                    async move { build_s3_client(&space, secrets.as_ref(), &sessions).await }
                })
                .await;
            let client = match client_res {
                Ok(Ok(c)) => c,
                Ok(Err(e)) => {
                    let _ = this.update(cx, |view, cx| {
                        if e.is_session_expired() {
                            view.session_expired_msg = Some(e.to_string());
                        } else if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                        cx.notify();
                    });
                    return;
                }
                Err(e) => {
                    let _ = this.update(cx, |view, cx| {
                        if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            let handle = rt.handle().clone();
            transfers.enqueue_download_version(
                &handle,
                client,
                space.id,
                bucket,
                key,
                dest,
                size_bytes,
                Some(version_id),
            );
            let _ = this.update(cx, |view, cx| {
                view.transfers_open = true;
                view.transfer_snapshot = view.transfers.list_transfers();
                view.ensure_transfer_polling(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn execute_delete_keys(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let Some(bucket) = self.selected_bucket() else {
            return;
        };
        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let rt = self.rt.clone();
        let tab_id = self.active_tab_id.clone();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let client = build_s3_client(&space, secrets.as_ref(), &sessions).await?;
                    delete_objects(&client, &bucket, &keys).await
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(Ok(count)) => {
                        if let Some(tab) = view.active_tab_mut() {
                            tab.selected_keys.clear();
                            tab.selection_anchor = None;
                        }
                        view.inspector = InspectorState::default();
                        view.status_note = Some(format!("Deleted {count} object(s)."));
                        if let Some(tid) = tab_id {
                            view.refresh_objects_for_tab(&tid, cx);
                        }
                    }
                    Ok(Err(e)) => {
                        if e.is_session_expired() {
                            view.session_expired_msg = Some(e.to_string());
                        } else if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                    }
                    Err(e) => {
                        if let Some(tab) = view.active_tab_mut() {
                            tab.last_error = Some(e.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ensure_transfer_polling(&mut self, cx: &mut Context<Self>) {
        if self.transfer_polling {
            return;
        }
        self.transfer_polling = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        let prev_active = view
                            .transfer_snapshot
                            .iter()
                            .filter(|t| t.status.is_active())
                            .count();
                        view.transfer_snapshot = view.transfers.list_transfers();
                        let now_active = view.transfers.active_count();
                        if prev_active > 0
                            && now_active == 0
                            && let Some(tid) = view.active_tab_id.clone()
                        {
                            view.refresh_objects_for_tab(&tid, cx);
                        }
                        cx.notify();
                        if now_active == 0 {
                            view.transfer_polling = false;
                            false
                        } else {
                            true
                        }
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn select_object_for_preview(
        &mut self,
        entry: ObjectEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let Some(bucket) = self.selected_bucket() else {
            return;
        };
        let prev_tab = self.inspector.tab;
        self.inspector = InspectorState {
            generation: self.inspector.generation.wrapping_add(1),
            tab: prev_tab,
            selected: Some((bucket.clone(), entry.clone())),
            content: InspectorContent::Loading,
            head: AsyncLoadState::Loading,
            tags: AsyncLoadState::Loading,
            versions: AsyncLoadState::Loading,
            ..Default::default()
        };
        let generation = self.inspector.generation;
        cx.notify();

        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let rt = self.rt.clone();
        let svg_renderer = cx.svg_renderer();
        let key = entry.key.clone();
        let filename = entry.display_name.clone();

        // Spawn metadata/tags/versions fetch in parallel
        self.spawn_metadata_fetch(generation, space.clone(), bucket.clone(), key.clone(), cx);

        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let client = build_s3_client(&space, secrets.as_ref(), &sessions).await?;
                    fetch_object_preview(&client, &bucket, &key).await
                })
                .await;

            let mut pdf_to_render: Option<(Vec<u8>, String, bool)> = None;

            let _ = this.update_in(cx, |view, window, cx| {
                if view.inspector.generation != generation {
                    return;
                }
                match res {
                    Ok(Ok(preview)) => match preview {
                        PreviewData::Image {
                            bytes,
                            content_type,
                            truncated,
                            ..
                        } => {
                            let kind = ImageKind::from_content_type(&content_type)
                                .unwrap_or(ImageKind::Other);
                            let mut img_state = ImageViewerState::new(
                                generation,
                                kind,
                                content_type.clone(),
                                bytes.clone(),
                                filename,
                                truncated,
                            );
                            let source_editor = if kind.is_svg() {
                                let text = String::from_utf8_lossy(&bytes).into_owned();
                                Some(cx.new(|cx| {
                                    EditorState::new(window, cx)
                                        .language("xml")
                                        .default_value(text)
                                }))
                            } else {
                                None
                            };
                            let decoded_res = decode_image_bytes(
                                kind,
                                &content_type,
                                img_state.raw_bytes.clone(),
                                svg_renderer,
                            );
                            img_state.is_loading = false;
                            match decoded_res {
                                Ok(d) => img_state.decoded = Some(d),
                                Err(e) => img_state.error = Some(e),
                            }
                            view.inspector.content = InspectorContent::Image {
                                state: img_state,
                                source_editor,
                            };
                        }
                        PreviewData::Pdf {
                            bytes, truncated, ..
                        } => {
                            let pdf_state = PdfViewerState::new(
                                generation,
                                bytes.clone(),
                                filename.clone(),
                                truncated,
                            );
                            view.inspector.content = InspectorContent::Pdf { state: pdf_state };
                            pdf_to_render = Some((bytes, filename, truncated));
                        }
                        PreviewData::Text {
                            language,
                            content,
                            truncated,
                            total_size,
                        } => {
                            view.inspector.content = InspectorContent::Text {
                                language,
                                content,
                                truncated,
                                total_size,
                            };
                        }
                        PreviewData::Table {
                            headers,
                            rows,
                            truncated,
                            total_size,
                            ..
                        } => {
                            view.inspector.content = InspectorContent::Table {
                                headers,
                                rows,
                                truncated,
                                total_size,
                            };
                        }
                        PreviewData::BinarySummary {
                            content_type,
                            size,
                            etag,
                            reason,
                        } => {
                            view.inspector.content = InspectorContent::BinarySummary {
                                content_type,
                                size,
                                etag,
                                reason,
                            };
                        }
                    },
                    Ok(Err(e)) => {
                        if e.is_session_expired() {
                            view.session_expired_msg = Some(e.to_string());
                        }
                        view.inspector.content = InspectorContent::Error(e.to_string());
                    }
                    Err(e) => {
                        view.inspector.content = InspectorContent::Error(e.to_string());
                    }
                }
                cx.notify();
            });

            // Offload PDF parsing and rasterization onto Tokio blocking pool so UI never freezes.
            if let Some((bytes, _filename, _truncated)) = pdf_to_render {
                let raw = Arc::new(bytes);
                let pdf_res = rt
                    .spawn_blocking(move || parse_and_render_pdf(raw, None))
                    .await;
                let _ = this.update_in(cx, |view, _window, cx| {
                    if view.inspector.generation != generation {
                        return;
                    }
                    if let InspectorContent::Pdf { state } = &mut view.inspector.content {
                        state.is_loading = false;
                        match pdf_res {
                            Ok(Ok((count, pages))) => {
                                state.page_count = count;
                                for p in pages {
                                    state.pages.insert(p.index, p.into_rendered());
                                }
                            }
                            Ok(Err(e)) => state.error = Some(e),
                            Err(e) => state.error = Some(e.to_string()),
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn refresh_inspector_metadata(&mut self, cx: &mut Context<Self>) {
        let Some(space) = self.active_space().cloned() else {
            return;
        };
        let Some((bucket, entry)) = self.inspector.selected.clone() else {
            return;
        };
        self.inspector.head = AsyncLoadState::Loading;
        self.inspector.tags = AsyncLoadState::Loading;
        self.inspector.versions = AsyncLoadState::Loading;
        let generation = self.inspector.generation;
        cx.notify();
        self.spawn_metadata_fetch(generation, space, bucket, entry.key, cx);
    }

    fn spawn_metadata_fetch(
        &self,
        generation: u64,
        space: Space,
        bucket: String,
        key: String,
        cx: &mut Context<Self>,
    ) {
        let secrets = self.secrets.clone();
        let sessions = self.sessions.clone();
        let rt = self.rt.clone();

        cx.spawn(async move |this, cx| {
            let client_res = rt
                .spawn(async move { build_s3_client(&space, secrets.as_ref(), &sessions).await })
                .await;
            let client = match client_res {
                Ok(Ok(c)) => c,
                Ok(Err(e)) => {
                    let msg = e.to_string();
                    let _ = this.update(cx, |view, cx| {
                        if view.inspector.generation == generation {
                            view.inspector.head = AsyncLoadState::Unavailable(msg.clone());
                            view.inspector.tags = AsyncLoadState::Unavailable(msg.clone());
                            view.inspector.versions = AsyncLoadState::Unavailable(msg);
                            cx.notify();
                        }
                    });
                    return;
                }
                Err(e) => {
                    let msg = e.to_string();
                    let _ = this.update(cx, |view, cx| {
                        if view.inspector.generation == generation {
                            view.inspector.head = AsyncLoadState::Unavailable(msg.clone());
                            view.inspector.tags = AsyncLoadState::Unavailable(msg.clone());
                            view.inspector.versions = AsyncLoadState::Unavailable(msg);
                            cx.notify();
                        }
                    });
                    return;
                }
            };

            let (c1, c2, c3) = (client.clone(), client.clone(), client);
            let (b1, b2, b3) = (bucket.clone(), bucket.clone(), bucket);
            let (k1, k2, k3) = (key.clone(), key.clone(), key);

            let head_fut = rt.spawn(async move { head_object(&c1, &b1, &k1).await });
            let tags_fut = rt.spawn(async move { get_object_tagging(&c2, &b2, &k2).await });
            let vers_fut = rt.spawn(async move { list_object_versions(&c3, &b3, &k3).await });

            if let Ok(res) = head_fut.await {
                let _ = this.update(cx, |view, cx| {
                    if view.inspector.generation == generation {
                        view.inspector.head = match res {
                            Ok(h) => AsyncLoadState::Loaded(h),
                            Err(e) => {
                                AsyncLoadState::Unavailable(friendly_s3_unavail(&e.to_string()))
                            }
                        };
                        cx.notify();
                    }
                });
            }
            if let Ok(res) = tags_fut.await {
                let _ = this.update(cx, |view, cx| {
                    if view.inspector.generation == generation {
                        view.inspector.tags = match res {
                            Ok(t) => AsyncLoadState::Loaded(t),
                            Err(e) => {
                                AsyncLoadState::Unavailable(friendly_s3_unavail(&e.to_string()))
                            }
                        };
                        cx.notify();
                    }
                });
            }
            if let Ok(res) = vers_fut.await {
                let _ = this.update(cx, |view, cx| {
                    if view.inspector.generation == generation {
                        view.inspector.versions = match res {
                            Ok(v) => AsyncLoadState::Loaded(v),
                            Err(e) => {
                                AsyncLoadState::Unavailable(friendly_s3_unavail(&e.to_string()))
                            }
                        };
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn open_preview_external(&mut self, cx: &mut Context<Self>) {
        let Some((bytes, filename)) = self.inspector.raw_preview_bytes() else {
            return;
        };
        let safe_name: String = filename
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let temp_path = std::env::temp_dir().join(format!("peti-preview-{safe_name}"));
        if let Err(e) = std::fs::write(&temp_path, bytes) {
            self.status_note = Some(format!("Failed to open preview externally: {e}"));
            cx.notify();
            return;
        }
        let path_str = temp_path.to_string_lossy().to_string();
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", &path_str])
            .spawn();
        self.status_note = Some(format!("Opened {filename} externally."));
        cx.notify();
    }

    fn handle_inspector_action(
        &mut self,
        action: InspectorAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            InspectorAction::Close => self.toggle_inspector(cx),
            InspectorAction::SetTab(tab) => {
                self.inspector.tab = tab;
                cx.notify();
            }
            InspectorAction::CopyS3Uri => {
                if let Some((bucket, entry)) = &self.inspector.selected {
                    let uri = S3Uri {
                        bucket: bucket.clone(),
                        key: entry.key.clone(),
                    }
                    .format_uri();
                    cx.write_to_clipboard(ClipboardItem::new_string(uri));
                    self.status_note = Some("Copied S3 URI.".to_string());
                    cx.notify();
                }
            }
            InspectorAction::CopyHttpsUrl => {
                if let Some((bucket, entry)) = &self.inspector.selected
                    && let Some(space) = self.active_space()
                {
                    let url = object_https_url(space, bucket, &entry.key);
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                    self.status_note = Some("Copied HTTPS URL.".to_string());
                    cx.notify();
                }
            }
            InspectorAction::CopyText { label, value } => {
                cx.write_to_clipboard(ClipboardItem::new_string(value));
                self.status_note = Some(format!("Copied {label}."));
                cx.notify();
            }
            InspectorAction::CopyPreviewText => {
                if let InspectorContent::Text { content, .. } = &self.inspector.content {
                    cx.write_to_clipboard(ClipboardItem::new_string(content.clone()));
                    self.status_note = Some("Copied preview text.".to_string());
                    cx.notify();
                }
            }
            InspectorAction::OpenPresignModal => {
                if let Some((bucket, entry)) = self.inspector.selected.clone() {
                    self.open_presign_modal(bucket, entry.key, entry.display_name, cx);
                }
            }
            InspectorAction::QuickPresign(ttl) => {
                let Some(space) = self.active_space().cloned() else {
                    return;
                };
                let Some((bucket, entry)) = self.inspector.selected.clone() else {
                    return;
                };
                let generation = self.inspector.generation;
                self.inspector.quick_presign_ttl = Some(ttl);
                self.inspector.quick_presign_loading = true;
                self.inspector.quick_presign_error = None;
                self.inspector.quick_presign_url = None;
                cx.notify();

                let secrets = self.secrets.clone();
                let sessions = self.sessions.clone();
                let rt = self.rt.clone();
                let key = entry.key;
                cx.spawn(async move |this, cx| {
                    let res = rt
                        .spawn(async move {
                            let client =
                                build_s3_client(&space, secrets.as_ref(), &sessions).await?;
                            presign_get_url(&client, &bucket, &key, ttl).await
                        })
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        if view.inspector.generation != generation {
                            return;
                        }
                        view.inspector.quick_presign_loading = false;
                        match res {
                            Ok(Ok(url)) => {
                                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                                view.inspector.quick_presign_url = Some(url);
                                view.status_note =
                                    Some(format!("Copied {} presigned URL.", ttl.short_label()));
                            }
                            Ok(Err(e)) => view.inspector.quick_presign_error = Some(e.to_string()),
                            Err(e) => view.inspector.quick_presign_error = Some(e.to_string()),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            InspectorAction::DownloadVersion {
                version_id,
                size_bytes,
            } => {
                if let Some((bucket, entry)) = self.inspector.selected.clone() {
                    self.download_object_version(
                        bucket,
                        entry.key,
                        entry.display_name,
                        version_id,
                        size_bytes,
                        cx,
                    );
                }
            }
            InspectorAction::RestoreVersion { version_id } => {
                if let Some((bucket, entry)) = self.inspector.selected.clone() {
                    self.request_confirmation(
                        MutationAction::RestoreVersion,
                        PendingConfirmationKind::RestoreVersion {
                            bucket,
                            key: entry.key,
                            version_id,
                        },
                        window,
                        cx,
                    );
                }
            }
            InspectorAction::RefreshMetadata => self.refresh_inspector_metadata(cx),
            InspectorAction::DownloadSelected => {
                if let Some((_, entry)) = self.inspector.selected.clone()
                    && let Some(tab) = self.active_tab_mut()
                {
                    tab.selected_keys.clear();
                    tab.selected_keys.insert(entry.key);
                }
                self.download_selected(cx);
            }
            InspectorAction::Image(img_action) => match img_action {
                ImageViewerAction::SaveToDisk => self.download_selected(cx),
                ImageViewerAction::CopyToClipboard => {
                    if let Some((bucket, entry)) = &self.inspector.selected {
                        let uri = S3Uri {
                            bucket: bucket.clone(),
                            key: entry.key.clone(),
                        }
                        .format_uri();
                        cx.write_to_clipboard(ClipboardItem::new_string(uri));
                        self.status_note = Some("Copied S3 URI.".to_string());
                        cx.notify();
                    }
                }
                ImageViewerAction::OpenExternal => self.open_preview_external(cx),
                other => {
                    if let InspectorContent::Image { state, .. } = &mut self.inspector.content {
                        match other {
                            ImageViewerAction::SetViewMode(m) => state.view_mode = m,
                            ImageViewerAction::SetBackdrop(b) => state.backdrop = b,
                            ImageViewerAction::ZoomFit => state.set_fit(),
                            ImageViewerAction::ZoomOut => state.zoom_out(),
                            ImageViewerAction::ZoomActual => state.set_actual_size(),
                            ImageViewerAction::ZoomIn => state.zoom_in(),
                            ImageViewerAction::SaveToDisk
                            | ImageViewerAction::CopyToClipboard
                            | ImageViewerAction::OpenExternal => {}
                        }
                        cx.notify();
                    }
                }
            },
            InspectorAction::Pdf(pdf_action) => match pdf_action {
                PdfViewerAction::SaveToDisk => self.download_selected(cx),
                PdfViewerAction::OpenExternal => self.open_preview_external(cx),
                other => {
                    if let InspectorContent::Pdf { state } = &mut self.inspector.content {
                        match other {
                            PdfViewerAction::PrevPage => {
                                state.current_page = state.current_page.saturating_sub(1);
                            }
                            PdfViewerAction::NextPage => {
                                if state.current_page + 1 < state.page_count {
                                    state.current_page += 1;
                                }
                            }
                            PdfViewerAction::SetMode(PdfPageMode::All) => {
                                state.mode = PdfPageMode::All;
                            }
                            PdfViewerAction::SetMode(PdfPageMode::Single) => {
                                state.mode = PdfPageMode::Single;
                            }
                            PdfViewerAction::ZoomOut => state.zoom_out(),
                            PdfViewerAction::ResetZoom => state.reset_zoom(),
                            PdfViewerAction::ZoomIn => state.zoom_in(),
                            PdfViewerAction::SaveToDisk | PdfViewerAction::OpenExternal => {}
                        }
                        cx.notify();
                    }
                }
            },
        }
    }

    fn handle_transfer_action(&mut self, action: TransfersPanelAction, cx: &mut Context<Self>) {
        match action {
            TransfersPanelAction::Close => self.toggle_transfers(cx),
            TransfersPanelAction::ClearCompleted => {
                self.transfers.clear_completed();
                self.transfer_snapshot = self.transfers.list_transfers();
                cx.notify();
            }
            TransfersPanelAction::Cancel(id) => {
                self.transfers.cancel(&id);
                self.transfer_snapshot = self.transfers.list_transfers();
                cx.notify();
            }
            TransfersPanelAction::Retry(id) => {
                let Some(space) = self.active_space().cloned() else {
                    return;
                };
                let secrets = self.secrets.clone();
                let sessions = self.sessions.clone();
                let transfers = self.transfers.clone();
                let rt = self.rt.clone();
                cx.spawn(async move |this, cx| {
                    let client_res =
                        rt.spawn(async move {
                            build_s3_client(&space, secrets.as_ref(), &sessions).await
                        })
                        .await;
                    if let Ok(Ok(client)) = client_res {
                        let handle = rt.handle().clone();
                        let _ = transfers.retry(&handle, client, &id);
                        let _ = this.update(cx, |view, cx| {
                            view.transfer_snapshot = view.transfers.list_transfers();
                            view.ensure_transfer_polling(cx);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
        }
    }

    fn handle_rail_peek_effect(&mut self, effect: RailPeekEffect, cx: &mut Context<Self>) {
        match effect {
            RailPeekEffect::None => {}
            RailPeekEffect::OpenNow => {
                if !self.spaces.is_empty() && self.rail_peek.open() {
                    cx.notify();
                }
            }
            RailPeekEffect::ScheduleOpen(token) => {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(
                            studio_shell::rail::RAIL_PEEK_OPEN_DELAY_MS,
                        ))
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        let allow = !view.spaces.is_empty() && !view.rail_open;
                        if view.rail_peek.on_open_timer_fired(token, allow) {
                            view.rail_peek.open();
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            RailPeekEffect::ScheduleClose(token) => {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(
                            studio_shell::rail::RAIL_PEEK_CLOSE_DELAY_MS,
                        ))
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        if view.rail_peek.on_close_timer_fired(token, false) {
                            view.rail_peek.dismiss(false);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    fn render_rail(
        &mut self,
        arc: ArcSpaceTheme,
        palette: StudioPalette,
        overlay: Option<studio_shell::rail::RailPeekRender>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_overlay = overlay.is_some();
        let active_transfers = self.transfers.active_count();
        let spaces = self.spaces.clone();
        let active_id = self.active_space_id.clone();

        let on_scroll = cx.listener(|this, ev, window, cx| {
            if let Some(delta) = this.swipe.on_scroll_event(ev, Instant::now())
                && !this.spaces.is_empty()
            {
                let cur = this
                    .active_space_id
                    .as_deref()
                    .and_then(|id| this.spaces.iter().position(|s| s.id == id))
                    .unwrap_or(0) as isize;
                let next = (cur + delta).rem_euclid(this.spaces.len() as isize) as usize;
                let next_id = this.spaces[next].id.clone();
                this.select_space(next_id, window, cx);
            }
        });
        let on_overlay_hover = cx.listener(|this, hovered: &bool, _, cx| {
            let eff = if *hovered {
                this.rail_peek.on_rail_enter(!this.rail_open)
            } else {
                this.rail_peek.on_rail_exit(false)
            };
            this.handle_rail_peek_effect(eff, cx);
        });
        let on_overlay_move = cx.listener(|this, _, _, _| {
            this.rail_peek.on_rail_move();
        });
        let on_overlay_down_out = cx.listener(|this, _, _, cx| {
            if this.rail_peek.dismiss(false) {
                cx.notify();
            }
        });

        let container = render_rail_container(
            overlay,
            self.rail_toggle_gen,
            arc,
            window,
            cx,
            on_scroll,
            on_overlay_hover,
            on_overlay_move,
            on_overlay_down_out,
        );

        let top_controls = render_rail_top_controls(
            "peti",
            is_overlay,
            arc,
            cx.listener(|this, _, _, cx| this.toggle_rail(cx)),
            cx.listener(|this, _, window, cx| {
                this.open_command_palette(window, cx);
            }),
        );

        container
            .child(top_controls)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .px(px(10.0))
                    .pt(px(6.0))
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .px(px(6.0))
                            .pb(px(2.0))
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(arc.chrome_text_muted)
                                    .child("SPACES"),
                            )
                            .child(
                                div()
                                    .id("rail-add-space")
                                    .size(px(22.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(arc.tab_hover_bg))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_space_modal(None, None, window, cx);
                                    }))
                                    .child(
                                        Icon::new(IconName::Plus)
                                            .size(px(13.0))
                                            .text_color(arc.chrome_text_secondary),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("rail-spaces-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(v_flex().gap(px(3.0)).children(spaces.into_iter().map(
                                |space| {
                                    let is_active = active_id.as_deref() == Some(space.id.as_str());
                                    let accent = parse_hex_color(&space.color);
                                    let icon_opt = workspace_icon_name(space.icon.as_deref());
                                    let monogram = workspace_monogram(&space.name, "P");
                                    let sp_select = space.id.clone();
                                    let sp_edit = space.clone();
                                    h_flex()
                                        .id(SharedString::from(format!("space-item-{}", space.id)))
                                        .h(px(36.0))
                                        .px(px(8.0))
                                        .rounded(px(9.0))
                                        .items_center()
                                        .gap(px(8.0))
                                        .cursor_pointer()
                                        .when(is_active, |row| {
                                            row.bg(arc.tab_active_bg)
                                                .border_1()
                                                .border_color(arc.tab_active_border)
                                        })
                                        .when(!is_active, |row| {
                                            row.hover(|s| s.bg(arc.tab_hover_bg))
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.select_space(sp_select.clone(), window, cx);
                                        }))
                                        .child(
                                            div()
                                                .size(px(22.0))
                                                .flex_shrink_0()
                                                .rounded(px(6.5))
                                                .bg(accent)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(match icon_opt {
                                                    Some(ic) => Icon::new(ic)
                                                        .size(px(12.5))
                                                        .text_color(gpui_kit::rgb(0xFFFFFF))
                                                        .into_any_element(),
                                                    None => div()
                                                        .text_size(px(11.0))
                                                        .font_weight(gpui_kit::FontWeight::BOLD)
                                                        .text_color(gpui_kit::rgb(0xFFFFFF))
                                                        .child(monogram)
                                                        .into_any_element(),
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(12.5))
                                                .font_weight(if is_active {
                                                    gpui_kit::FontWeight::SEMIBOLD
                                                } else {
                                                    gpui_kit::FontWeight::MEDIUM
                                                })
                                                .text_color(arc.chrome_text)
                                                .truncate()
                                                .child(space.name.clone()),
                                        )
                                        .when(space.is_protected, |row| {
                                            row.child(
                                                Icon::new(IconName::Shield)
                                                    .size(px(12.0))
                                                    .text_color(palette.warning),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "space-edit-{}",
                                                    space.id
                                                )))
                                                .size(px(22.0))
                                                .rounded(px(5.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(|s| s.bg(arc.dock_hover_bg))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.open_space_modal(
                                                            Some(sp_edit.clone()),
                                                            None,
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(
                                                    Icon::new(IconName::Pencil)
                                                        .size(px(11.0))
                                                        .text_color(arc.chrome_text_muted),
                                                ),
                                        )
                                },
                            ))),
                    ),
            )
            // Rail footer actions
            .child(
                v_flex()
                    .flex_shrink_0()
                    .p(px(10.0))
                    .gap(px(4.0))
                    .border_t_1()
                    .border_color(arc.chrome_divider)
                    .child(
                        h_flex()
                            .id("rail-palette-toggle")
                            .h(px(32.0))
                            .px(px(8.0))
                            .rounded(px(8.0))
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .hover(|s| s.bg(arc.dock_hover_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_command_palette(window, cx);
                            }))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(IconName::Search)
                                            .size(px(14.0))
                                            .text_color(arc.chrome_text_secondary),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(arc.chrome_text)
                                            .child("Command Palette"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(arc.chrome_text_muted)
                                    .child("Ctrl+K"),
                            ),
                    )
                    .child(
                        h_flex()
                            .id("rail-transfers-toggle")
                            .h(px(32.0))
                            .px(px(8.0))
                            .rounded(px(8.0))
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .when(self.transfers_open, |d| d.bg(arc.dock_active_bg))
                            .when(!self.transfers_open, |d| {
                                d.hover(|s| s.bg(arc.dock_hover_bg))
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_transfers(cx)))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(IconName::ArrowUpDown)
                                            .size(px(14.0))
                                            .text_color(arc.chrome_text_secondary),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(arc.chrome_text)
                                            .child("Transfers"),
                                    ),
                            )
                            .when(active_transfers > 0, |row| {
                                row.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(arc.space_accent)
                                        .text_size(px(10.0))
                                        .font_weight(gpui_kit::FontWeight::BOLD)
                                        .text_color(gpui_kit::rgb(0x04231A))
                                        .child(active_transfers.to_string()),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .id("rail-settings-toggle")
                            .h(px(32.0))
                            .px(px(8.0))
                            .rounded(px(8.0))
                            .items_center()
                            .gap(px(8.0))
                            .cursor_pointer()
                            .when(self.view_mode == WorkspaceView::Settings, |d| {
                                d.bg(arc.dock_active_bg)
                            })
                            .when(self.view_mode != WorkspaceView::Settings, |d| {
                                d.hover(|s| s.bg(arc.dock_hover_bg))
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.view_mode = if this.view_mode == WorkspaceView::Settings {
                                    WorkspaceView::Browser
                                } else {
                                    WorkspaceView::Settings
                                };
                                cx.notify();
                            }))
                            .child(
                                Icon::new(IconName::Settings)
                                    .size(px(14.0))
                                    .text_color(arc.chrome_text_secondary),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(arc.chrome_text)
                                    .child("Settings"),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_buckets_drawer(
        &mut self,
        arc: ArcSpaceTheme,
        palette: StudioPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self
            .bucket_filter
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let filtered_buckets: Vec<String> = self
            .buckets
            .iter()
            .filter(|b| query.is_empty() || b.to_ascii_lowercase().contains(&query))
            .cloned()
            .collect();
        let selected_bucket = self.selected_bucket();
        let bookmarks = self.bookmarks.clone();
        let renaming_id = self.renaming_bookmark_id.clone();

        v_flex()
            .id("buckets-drawer")
            .w(px(236.0))
            .h_full()
            .flex_shrink_0()
            .bg(arc.canvas_surface)
            .border_r_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .h(px(38.0))
                    .px(px(10.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(palette.hairline_subtle)
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_secondary)
                            .child("BUCKETS"),
                    )
                    .child(
                        h_flex()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .id("drawer-add-bucket")
                                    .size(px(24.0))
                                    .rounded(px(5.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(palette.subtle_hover))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.new_bucket_open = !this.new_bucket_open;
                                        if this.new_bucket_open {
                                            this.new_bucket_input
                                                .update(cx, |s, cx| s.focus(window, cx));
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        Icon::new(IconName::Plus)
                                            .size(px(13.0))
                                            .text_color(palette.text_secondary),
                                    ),
                            )
                            .child(
                                div()
                                    .id("drawer-refresh-buckets")
                                    .size(px(24.0))
                                    .rounded(px(5.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(palette.subtle_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_buckets(cx);
                                    }))
                                    .child(if self.is_loading_buckets {
                                        Spinner::new().xsmall().into_any_element()
                                    } else {
                                        Icon::new(IconName::RefreshCw)
                                            .size(px(12.5))
                                            .text_color(palette.text_secondary)
                                            .into_any_element()
                                    }),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .p(px(8.0))
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .child(Input::new(&self.bucket_filter).xsmall())
                    .when(self.new_bucket_open, |col| {
                        col.child(
                            h_flex()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Input::new(&self.new_bucket_input).xsmall()),
                                )
                                .child(
                                    Button::new("add-bucket-go")
                                        .primary()
                                        .xsmall()
                                        .label("Add")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_add_manual_bucket(window, cx);
                                        })),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .id("drawer-buckets-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(6.0))
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .children(filtered_buckets.into_iter().map(|bname| {
                                let active = selected_bucket.as_deref() == Some(bname.as_str());
                                let b_click = bname.clone();
                                let b_new_tab = bname.clone();
                                h_flex()
                                    .id(SharedString::from(format!("bucket-{bname}")))
                                    .h(px(29.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .items_center()
                                    .justify_between()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .when(active, |r| {
                                        r.bg(arc.space_accent_soft).text_color(arc.space_accent)
                                    })
                                    .when(!active, |r| {
                                        r.text_color(palette.text_secondary)
                                            .hover(|s| s.bg(palette.subtle_hover))
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.select_bucket(
                                            b_click.clone(),
                                            String::new(),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .items_center()
                                            .gap(px(7.0))
                                            .child(Icon::new(IconName::HardDrive).size(px(12.5)))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(if active {
                                                        gpui_kit::FontWeight::SEMIBOLD
                                                    } else {
                                                        gpui_kit::FontWeight::NORMAL
                                                    })
                                                    .truncate()
                                                    .child(bname.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "bucket-newtab-{bname}"
                                            )))
                                            .size(px(18.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .hover(|s| s.bg(palette.subtle_fill))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.create_tab(
                                                    Some(b_new_tab.clone()),
                                                    String::new(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                Icon::new(IconName::Plus)
                                                    .size(px(10.5))
                                                    .text_color(palette.text_muted),
                                            ),
                                    )
                            })),
                    ),
            )
            // Bookmarks section with jump, open-in-new-tab, rename, and delete
            .when(!bookmarks.is_empty(), |col| {
                col.child(
                    v_flex()
                        .flex_shrink_0()
                        .max_h(px(210.0))
                        .border_t_1()
                        .border_color(palette.hairline_subtle)
                        .px(px(6.0))
                        .py(px(8.0))
                        .gap(px(3.0))
                        .child(
                            div()
                                .px(px(6.0))
                                .text_size(px(10.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_muted)
                                .child("BOOKMARKS"),
                        )
                        .child(
                            div()
                                .id("drawer-bookmarks-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(v_flex().gap(px(2.0)).children(bookmarks.into_iter().map(
                                    |bm| {
                                        if renaming_id.as_deref() == Some(bm.id.as_str()) {
                                            return h_flex()
                                                .id(SharedString::from(format!(
                                                    "bm-edit-{}",
                                                    bm.id
                                                )))
                                                .px(px(4.0))
                                                .gap(px(3.0))
                                                .items_center()
                                                .child(
                                                    div().flex_1().min_w_0().child(
                                                        Input::new(&self.rename_bookmark_input)
                                                            .xsmall(),
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .id("bm-rename-save")
                                                        .size(px(20.0))
                                                        .rounded(px(4.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(palette.subtle_hover))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.confirm_rename_bookmark(cx);
                                                        }))
                                                        .child(
                                                            Icon::new(IconName::Check)
                                                                .size(px(11.0))
                                                                .text_color(arc.space_accent),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("bm-rename-cancel")
                                                        .size(px(20.0))
                                                        .rounded(px(4.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(palette.subtle_hover))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.renaming_bookmark_id = None;
                                                            cx.notify();
                                                        }))
                                                        .child(
                                                            Icon::new(IconName::X)
                                                                .size(px(11.0))
                                                                .text_color(palette.text_muted),
                                                        ),
                                                )
                                                .into_any_element();
                                        }

                                        let b_jump = bm.bucket.clone();
                                        let p_jump = bm.prefix.clone();
                                        let b_tab = bm.bucket.clone();
                                        let p_tab = bm.prefix.clone();
                                        let bm_rename = bm.clone();
                                        let id_del = bm.id.clone();
                                        h_flex()
                                            .id(SharedString::from(format!("bm-{}", bm.id)))
                                            .h(px(27.0))
                                            .px(px(6.0))
                                            .rounded(px(6.0))
                                            .items_center()
                                            .justify_between()
                                            .gap(px(3.0))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(palette.subtle_hover))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.select_bucket(
                                                    b_jump.clone(),
                                                    p_jump.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                h_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .child(
                                                        Icon::new(IconName::Pin)
                                                            .size(px(11.0))
                                                            .text_color(arc.space_accent),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.5))
                                                            .text_color(palette.text_primary)
                                                            .truncate()
                                                            .child(bm.label.clone()),
                                                    ),
                                            )
                                            .child(
                                                h_flex()
                                                    .flex_shrink_0()
                                                    .gap(px(1.0))
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "bm-tab-{}",
                                                                bm.id
                                                            )))
                                                            .size(px(18.0))
                                                            .rounded(px(4.0))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .hover(|s| s.bg(palette.subtle_fill))
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    cx.stop_propagation();
                                                                    this.create_tab(
                                                                        Some(b_tab.clone()),
                                                                        p_tab.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(
                                                                Icon::new(IconName::Plus)
                                                                    .size(px(9.5))
                                                                    .text_color(palette.text_muted),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "bm-ren-{}",
                                                                bm.id
                                                            )))
                                                            .size(px(18.0))
                                                            .rounded(px(4.0))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .hover(|s| s.bg(palette.subtle_fill))
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    cx.stop_propagation();
                                                                    this.start_rename_bookmark(
                                                                        bm_rename.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(
                                                                Icon::new(IconName::Pencil)
                                                                    .size(px(9.5))
                                                                    .text_color(palette.text_muted),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "bm-del-{}",
                                                                bm.id
                                                            )))
                                                            .size(px(18.0))
                                                            .rounded(px(4.0))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .hover(|s| s.bg(palette.subtle_fill))
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    cx.stop_propagation();
                                                                    let _ = this
                                                                        .storage
                                                                        .delete_bookmark(&id_del);
                                                                    if let Some(sid) = this
                                                                        .active_space_id
                                                                        .as_deref()
                                                                    {
                                                                        this.bookmarks = this
                                                                            .storage
                                                                            .list_bookmarks(sid)
                                                                            .unwrap_or_default();
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(
                                                                Icon::new(IconName::X)
                                                                    .size(px(9.5))
                                                                    .text_color(palette.text_muted),
                                                            ),
                                                    ),
                                            )
                                            .into_any_element()
                                    },
                                ))),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_browser_canvas(
        &mut self,
        arc: ArcSpaceTheme,
        palette: StudioPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(active_space) = self.active_space().cloned() else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .p(px(32.0))
                .gap(px(12.0))
                .child(img(self.app_icon.clone()).size(px(56.0)).rounded(px(14.0)))
                .child(
                    div()
                        .text_size(px(18.0))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("Welcome to Peti"),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(palette.text_muted)
                        .child("Connect AWS S3, Cloudflare R2, MinIO, LocalStack, B2, DigitalOcean Spaces, or Wasabi."),
                )
                .child(
                    div()
                        .id("welcome-add-space")
                        .mt(px(4.0))
                        .h(px(34.0))
                        .px(px(16.0))
                        .rounded(px(8.0))
                        .bg(rgb(0x2563EB))
                        .hover(|s| s.bg(rgb(0x3B82F6)))
                        .active(|s| s.bg(rgb(0x1D4ED8)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(rgb(0xF7F7FB))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_space_modal(None, None, window, cx);
                        }))
                        .child("New Space"),
                )
                .into_any_element();
        };

        let entries = self.filtered_sorted_entries(cx);
        let entry_count = entries.len();
        let selected_count = self.active_tab().map_or(0, |t| t.selected_keys.len());
        let mono_font = cx.theme().mono_font_family.clone();
        let bucket_opt = self.selected_bucket();
        let prefix = self.current_prefix();
        let last_error = self.active_tab().and_then(|t| t.last_error.clone());
        let is_protected = active_space.is_protected;

        let crumbs: Vec<(String, String)> = if bucket_opt.is_some() {
            let mut list = vec![("root".to_string(), String::new())];
            let mut acc = String::new();
            for part in prefix.split('/').filter(|s| !s.is_empty()) {
                acc.push_str(part);
                acc.push('/');
                list.push((part.to_string(), acc.clone()));
            }
            list
        } else {
            Vec::new()
        };

        let left_status = if let Some(msg) = self.status_note.clone() {
            msg
        } else if let Some(b) = &bucket_opt {
            if selected_count > 0 {
                format!("s3://{b}/{prefix} · {entry_count} items · {selected_count} selected")
            } else {
                format!("s3://{b}/{prefix} · {entry_count} items")
            }
        } else {
            format!("{} buckets", self.buckets.len())
        };
        let right_status = format!(
            "{} · {}{}",
            active_space.name,
            active_space.auth_mode.label(),
            if is_protected { " · Protected" } else { "" }
        );

        let expired_banner = self.session_expired_msg.clone().map(|msg| {
            h_flex()
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .flex_shrink_0()
                .bg(palette.warning.opacity(0.16))
                .border_b_1()
                .border_color(palette.warning)
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .min_w_0()
                        .child(
                            Icon::new(IconName::CircleAlert)
                                .size(px(14.5))
                                .text_color(palette.warning),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(format!("Session expired — Re-authenticate ({msg})")),
                        ),
                )
                .child(
                    Button::new("session-reauth-btn")
                        .primary()
                        .xsmall()
                        .label("Re-authenticate")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.handle_session_reauth(window, cx);
                        })),
                )
        });

        let entity_tab = cx.entity().clone();
        let tab_bar = render_tab_bar(
            &self.tabs,
            self.active_tab_id.as_deref(),
            is_protected,
            arc,
            palette,
            move |action, window, cx| {
                entity_tab.update(cx, |view, cx| match action {
                    TabBarAction::Select(id) => view.switch_to_tab(id, window, cx),
                    TabBarAction::Close(id) => view.close_tab(id, window, cx),
                    TabBarAction::NewTab => view.create_tab(None, String::new(), window, cx),
                });
            },
        );

        let drop_label = bucket_opt
            .as_ref()
            .map(|b| format!("Drop files or folders to upload to s3://{b}/{prefix}"))
            .unwrap_or_else(|| "Select a bucket first to upload dropped files".to_string());

        let main_pane = v_flex()
            .id("browser-drop-zone")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .relative()
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style
                    .border_2()
                    .border_color(arc.space_accent)
                    .bg(arc.space_accent_soft.opacity(0.35))
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let list = paths.paths().to_vec();
                this.handle_local_paths_for_upload(list, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.row_context_menu.is_some() {
                        this.row_context_menu = None;
                        cx.notify();
                    }
                }),
            )
            // Address bar + filter
            .child(
                h_flex()
                    .h(px(38.0))
                    .px(px(10.0))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.0))
                    .border_b_1()
                    .border_color(palette.hairline_subtle)
                    .child(
                        div()
                            .id("toggle-drawer-btn")
                            .size(px(26.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.subtle_hover))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_drawer(cx)))
                            .child(
                                Icon::new(if self.drawer_open {
                                    IconName::PanelLeftClose
                                } else {
                                    IconName::PanelLeftOpen
                                })
                                .size(px(13.5))
                                .text_color(palette.text_secondary),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.path_input).xsmall()),
                    )
                    .child(
                        div()
                            .w(px(165.0))
                            .flex_shrink_0()
                            .child(Input::new(&self.object_filter).xsmall()),
                    )
                    .child(
                        div()
                            .id("toolbar-palette-btn")
                            .h(px(26.0))
                            .px(px(7.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(palette.hairline)
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.subtle_hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_command_palette(window, cx);
                            }))
                            .child(
                                Icon::new(IconName::Search)
                                    .size(px(11.5))
                                    .text_color(palette.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(palette.text_muted)
                                    .child("Ctrl+K"),
                            ),
                    ),
            )
            // Breadcrumbs + Toolbar
            .child(
                h_flex()
                    .h(px(36.0))
                    .px(px(10.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .border_b_1()
                    .border_color(palette.hairline_subtle)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(3.0))
                            .overflow_hidden()
                            .when_some(bucket_opt.clone(), |row, bname| {
                                row.child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(arc.space_accent)
                                        .child(bname),
                                )
                                .children(
                                    crumbs.into_iter().enumerate().map(|(ix, (label, p))| {
                                        let b_click = bucket_opt.clone().unwrap();
                                        h_flex()
                                            .items_center()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(palette.text_muted)
                                                    .child("/"),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!("crumb-{ix}")))
                                                    .px(px(4.0))
                                                    .py(px(1.5))
                                                    .rounded(px(4.0))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(palette.subtle_hover))
                                                    .text_size(px(11.5))
                                                    .text_color(palette.text_secondary)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.select_bucket(
                                                                b_click.clone(),
                                                                p.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(
                                                        if ix == 0 { "" } else { label.as_str() }
                                                            .to_string(),
                                                    ),
                                            )
                                    }),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(4.0))
                            .when(bucket_opt.is_some(), |bar| {
                                let b_pin = bucket_opt.clone().unwrap();
                                let p_pin = prefix.clone();
                                bar.child(
                                    Button::new("tb-upload-files")
                                        .primary()
                                        .xsmall()
                                        .label("Upload")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.upload_files(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("tb-upload-folder")
                                        .outline()
                                        .xsmall()
                                        .label("Upload Folder")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.upload_folder(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("tb-new-folder")
                                        .outline()
                                        .xsmall()
                                        .label("New Folder")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.new_folder_open = !this.new_folder_open;
                                            if this.new_folder_open {
                                                this.new_folder_input
                                                    .update(cx, |s, cx| s.focus(window, cx));
                                            }
                                            cx.notify();
                                        })),
                                )
                                .when(selected_count > 0, |b| {
                                    b.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded_full()
                                            .bg(arc.space_accent_soft)
                                            .text_size(px(10.0))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(arc.space_accent)
                                            .child(format!("{selected_count} sel")),
                                    )
                                    .child(
                                        Button::new("tb-download")
                                            .outline()
                                            .xsmall()
                                            .label(if selected_count > 1 {
                                                format!("Download ({selected_count})")
                                            } else {
                                                "Download".to_string()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.download_selected(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("tb-delete")
                                            .danger()
                                            .xsmall()
                                            .label(format!("Delete ({selected_count})"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let keys: Vec<String> = this
                                                    .active_tab()
                                                    .map(|t| {
                                                        t.selected_keys.iter().cloned().collect()
                                                    })
                                                    .unwrap_or_default();
                                                if !keys.is_empty() {
                                                    this.request_confirmation(
                                                        MutationAction::Delete,
                                                        PendingConfirmationKind::Delete { keys },
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            })),
                                    )
                                })
                                .child(
                                    div()
                                        .id("tb-bookmark")
                                        .size(px(26.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(palette.subtle_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.pin_bookmark(b_pin.clone(), p_pin.clone(), cx);
                                        }))
                                        .child(
                                            Icon::new(IconName::Pin)
                                                .size(px(13.0))
                                                .text_color(palette.text_secondary),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("tb-refresh")
                                        .size(px(26.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(palette.subtle_hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(tid) = this.active_tab_id.clone() {
                                                this.refresh_objects_for_tab(&tid, cx);
                                            }
                                        }))
                                        .child(
                                            Icon::new(IconName::RefreshCw)
                                                .size(px(13.0))
                                                .text_color(palette.text_secondary),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .id("tb-toggle-inspector")
                                    .size(px(26.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .when(self.inspector_open, |d| d.bg(arc.space_accent_soft))
                                    .when(!self.inspector_open, |d| {
                                        d.hover(|s| s.bg(palette.subtle_hover))
                                    })
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.toggle_inspector(cx)),
                                    )
                                    .child(
                                        Icon::new(IconName::PanelRight).size(px(13.5)).text_color(
                                            if self.inspector_open {
                                                arc.space_accent
                                            } else {
                                                palette.text_secondary
                                            },
                                        ),
                                    ),
                            ),
                    ),
            )
            // Inline New Folder prompt
            .when(self.new_folder_open, |col| {
                col.child(
                    h_flex()
                        .px(px(12.0))
                        .py(px(7.0))
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .bg(arc.canvas_surface)
                        .border_b_1()
                        .border_color(palette.hairline_subtle)
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette.text_secondary)
                                .child("New folder:"),
                        )
                        .child(
                            div()
                                .w(px(260.0))
                                .child(Input::new(&self.new_folder_input).xsmall()),
                        )
                        .child(
                            Button::new("confirm-new-folder")
                                .primary()
                                .xsmall()
                                .label("Create")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_create_folder(window, cx);
                                })),
                        )
                        .child(
                            Button::new("cancel-new-folder")
                                .ghost()
                                .xsmall()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.new_folder_open = false;
                                    cx.notify();
                                })),
                        ),
                )
            })
            // Inline error bar
            .when_some(last_error, |col, err| {
                col.child(
                    h_flex()
                        .px(px(12.0))
                        .py(px(7.0))
                        .flex_shrink_0()
                        .bg(palette.danger.opacity(0.12))
                        .border_b_1()
                        .border_color(palette.danger)
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(11.5))
                                .text_color(palette.danger)
                                .truncate()
                                .child(err),
                        )
                        .child(
                            div()
                                .id("dismiss-error")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(tab) = this.active_tab_mut() {
                                        tab.last_error = None;
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    Icon::new(IconName::X)
                                        .size(px(12.0))
                                        .text_color(palette.danger),
                                ),
                        ),
                )
            })
            // Object Table Header + Virtualized Body
            .child(self.render_object_table(
                entries,
                bucket_opt.clone(),
                arc,
                palette,
                mono_font,
                cx,
            ))
            // Subtle drop-hint footer when a bucket is open
            .when(bucket_opt.is_some(), |col| {
                col.child(
                    h_flex()
                        .h(px(22.0))
                        .px(px(10.0))
                        .flex_shrink_0()
                        .border_t_1()
                        .border_color(palette.hairline_subtle)
                        .bg(arc.canvas_surface.opacity(0.5))
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Icon::new(IconName::Upload)
                                .size(px(10.0))
                                .text_color(palette.text_muted),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette.text_muted)
                                .truncate()
                                .child(drop_label),
                        ),
                )
            })
            // Collapsible Bottom Transfer Queue
            .when(self.transfers_open, |col| {
                let items = self.transfer_snapshot.clone();
                let entity = cx.entity().clone();
                col.child(render_transfers_panel(
                    &items,
                    arc,
                    palette,
                    move |action, _window, cx| {
                        entity.update(cx, |view, cx| view.handle_transfer_action(action, cx));
                    },
                ))
            });

        let inspector_el = if self.inspector_open {
            let entity = cx.entity().clone();
            Some(render_inspector_panel(
                &self.inspector,
                arc,
                palette,
                cx,
                move |action, window, cx| {
                    entity.update(cx, |view, cx| {
                        view.handle_inspector_action(action, window, cx)
                    });
                },
            ))
        } else {
            None
        };

        v_flex()
            .size_full()
            .when_some(expired_banner, |col, b| col.child(b))
            .child(tab_bar)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .when(self.drawer_open, |row| {
                        row.child(self.render_buckets_drawer(arc, palette, cx))
                    })
                    .child(main_pane)
                    .when_some(inspector_el, |row, el| row.child(el)),
            )
            .child(render_status_strip(palette, left_status, right_status))
            .into_any_element()
    }

    fn render_object_table(
        &self,
        entries: Vec<ObjectEntry>,
        bucket_opt: Option<String>,
        arc: ArcSpaceTheme,
        palette: StudioPalette,
        mono_font: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if bucket_opt.is_none() {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::HardDrive)
                        .size(px(22.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(palette.text_secondary)
                        .child("Select a bucket from the left drawer"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .child("Or enter an s3://bucket/prefix/ URI above · Press Ctrl+K to jump."),
                )
                .into_any_element();
        }

        let is_loading = self.active_tab().is_some_and(|t| t.is_loading);
        if is_loading {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(Spinner::new())
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child("Listing objects…"),
                )
                .into_any_element();
        }

        if entries.is_empty() {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::Folder)
                        .size(px(22.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(palette.text_secondary)
                        .child("This prefix is empty"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .child("Drag & drop files or folders here to upload."),
                )
                .into_any_element();
        }

        let (sort_col, sort_asc, selected_keys) = self
            .active_tab()
            .map(|t| (t.sort_col, t.sort_asc, t.selected_keys.clone()))
            .unwrap_or((SortColumn::Name, true, HashSet::new()));

        let header_cell =
            |id: &'static str, label: &'static str, col: SortColumn, width: Option<f32>| {
                let is_sorted = sort_col == col;
                let arrow = if is_sorted {
                    if sort_asc { " ↑" } else { " ↓" }
                } else {
                    ""
                };
                let mut el = div()
                    .id(id)
                    .h_full()
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(|s| s.text_color(palette.text_primary))
                    .text_size(px(10.5))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(if is_sorted {
                        arc.space_accent
                    } else {
                        palette.text_muted
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_sort(col, cx)))
                    .child(format!("{label}{arrow}"));
                if let Some(w) = width {
                    el = el.w(px(w)).flex_shrink_0();
                } else {
                    el = el.flex_1().min_w_0();
                }
                el
            };

        let count = entries.len();
        let bucket_for_nav = bucket_opt.unwrap();
        let all_entries_for_range = entries.clone();

        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                h_flex()
                    .h(px(30.0))
                    .w_full()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .bg(arc.canvas_surface)
                    .child(header_cell("sort-name", "NAME", SortColumn::Name, None))
                    .child(header_cell(
                        "sort-size",
                        "SIZE",
                        SortColumn::Size,
                        Some(92.0),
                    ))
                    .child(header_cell(
                        "sort-mod",
                        "MODIFIED",
                        SortColumn::Modified,
                        Some(138.0),
                    ))
                    .child(header_cell(
                        "sort-class",
                        "CLASS",
                        SortColumn::StorageClass,
                        Some(104.0),
                    )),
            )
            .child(
                uniform_list(
                    "objects-virtual-list",
                    count,
                    cx.processor(move |_this, range: std::ops::Range<usize>, _window, cx| {
                        let mut rows = Vec::with_capacity(range.len());
                        for ix in range {
                            let Some(entry) = entries.get(ix) else {
                                continue;
                            };
                            let is_selected = selected_keys.contains(&entry.key);
                            let e_click = entry.clone();
                            let e_ctx = entry.clone();
                            let b_nav = bucket_for_nav.clone();
                            let b_ctx = bucket_for_nav.clone();
                            let range_entries = all_entries_for_range.clone();
                            let icon = file_icon_for_name(&entry.display_name, entry.is_folder);
                            let icon_color = if entry.is_folder {
                                arc.space_accent
                            } else {
                                palette.text_secondary
                            };
                            let size_text = if entry.is_folder {
                                "—".to_string()
                            } else {
                                format_bytes(entry.size_bytes)
                            };
                            let mod_text = format_timestamp(entry.last_modified);
                            let class_text =
                                entry.storage_class.clone().unwrap_or_else(|| "—".into());

                            rows.push(
                                h_flex()
                                    .id(("obj-row", ix))
                                    .w_full()
                                    .h(px(32.0))
                                    .flex_shrink_0()
                                    .items_center()
                                    .border_b_1()
                                    .border_color(palette.hairline_subtle)
                                    .cursor_pointer()
                                    .when(is_selected, |r| r.bg(arc.space_accent_soft))
                                    .when(!is_selected && ix % 2 == 1, |r| r.bg(palette.row_alt))
                                    .when(!is_selected, |r| r.hover(|s| s.bg(palette.subtle_hover)))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |view, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            if let Some(tab) = view.active_tab_mut()
                                                && !tab.selected_keys.contains(&e_ctx.key)
                                            {
                                                tab.selected_keys.clear();
                                                tab.selected_keys.insert(e_ctx.key.clone());
                                                tab.selection_anchor = Some(e_ctx.key.clone());
                                            }
                                            view.row_context_menu = Some(RowContextMenu {
                                                position: ev.position,
                                                bucket: b_ctx.clone(),
                                                entry: e_ctx.clone(),
                                            });
                                            cx.notify();
                                        }),
                                    )
                                    .on_click(cx.listener(
                                        move |view, ev: &gpui_kit::ClickEvent, window, cx| {
                                            view.row_context_menu = None;
                                            let mods = ev.modifiers();
                                            if mods.shift {
                                                if let Some(tab) = view.active_tab_mut() {
                                                    let anchor_idx = tab
                                                        .selection_anchor
                                                        .as_deref()
                                                        .and_then(|ak| {
                                                            range_entries
                                                                .iter()
                                                                .position(|x| x.key == ak)
                                                        })
                                                        .unwrap_or(ix);
                                                    let (start, end) = if anchor_idx <= ix {
                                                        (anchor_idx, ix)
                                                    } else {
                                                        (ix, anchor_idx)
                                                    };
                                                    tab.selected_keys.clear();
                                                    for item in &range_entries[start..=end] {
                                                        tab.selected_keys.insert(item.key.clone());
                                                    }
                                                }
                                                cx.notify();
                                            } else if mods.control {
                                                if let Some(tab) = view.active_tab_mut() {
                                                    if tab.selected_keys.contains(&e_click.key) {
                                                        tab.selected_keys.remove(&e_click.key);
                                                    } else {
                                                        tab.selected_keys
                                                            .insert(e_click.key.clone());
                                                    }
                                                    tab.selection_anchor =
                                                        Some(e_click.key.clone());
                                                }
                                                cx.notify();
                                            } else if e_click.is_folder {
                                                view.select_bucket(
                                                    b_nav.clone(),
                                                    e_click.key.clone(),
                                                    window,
                                                    cx,
                                                );
                                            } else {
                                                if let Some(tab) = view.active_tab_mut() {
                                                    tab.selected_keys.clear();
                                                    tab.selected_keys.insert(e_click.key.clone());
                                                    tab.selection_anchor =
                                                        Some(e_click.key.clone());
                                                }
                                                view.select_object_for_preview(
                                                    e_click.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        },
                                    ))
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .px(px(10.0))
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                Icon::new(icon)
                                                    .size(px(13.5))
                                                    .text_color(icon_color),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(if entry.is_folder {
                                                        gpui_kit::FontWeight::MEDIUM
                                                    } else {
                                                        gpui_kit::FontWeight::NORMAL
                                                    })
                                                    .text_color(palette.text_primary)
                                                    .truncate()
                                                    .child(entry.display_name.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w(px(92.0))
                                            .flex_shrink_0()
                                            .px(px(10.0))
                                            .font_family(mono_font.clone())
                                            .text_size(px(11.0))
                                            .text_color(palette.text_secondary)
                                            .child(size_text),
                                    )
                                    .child(
                                        div()
                                            .w(px(138.0))
                                            .flex_shrink_0()
                                            .px(px(10.0))
                                            .font_family(mono_font.clone())
                                            .text_size(px(11.0))
                                            .text_color(palette.text_muted)
                                            .child(mod_text),
                                    )
                                    .child(
                                        div()
                                            .w(px(104.0))
                                            .flex_shrink_0()
                                            .px(px(10.0))
                                            .text_size(px(10.5))
                                            .text_color(palette.text_muted)
                                            .truncate()
                                            .child(class_text),
                                    ),
                            );
                        }
                        rows
                    }),
                )
                .flex_1()
                .size_full(),
            )
            .into_any_element()
    }

    fn render_row_context_menu(
        &self,
        menu: &RowContextMenu,
        arc: ArcSpaceTheme,
        palette: StudioPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_folder = menu.entry.is_folder;
        let bucket = menu.bucket.clone();
        let entry = menu.entry.clone();
        let selected_count = self.active_tab().map_or(1, |t| t.selected_keys.len());

        let x = f32::from(menu.position.x).max(8.0);
        let y = f32::from(menu.position.y).max(8.0);

        type CtxClick = Box<dyn Fn(&mut PetiView, &mut Window, &mut Context<PetiView>)>;
        let item =
            |id: &'static str, icon: IconName, label: String, danger: bool, on_click: CtxClick| {
                h_flex()
                    .id(id)
                    .h(px(28.0))
                    .px(px(9.0))
                    .rounded(px(5.0))
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .text_color(if danger {
                        palette.danger
                    } else {
                        palette.text_primary
                    })
                    .hover(|s| {
                        s.bg(if danger {
                            palette.danger.opacity(0.14)
                        } else {
                            palette.subtle_hover
                        })
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.row_context_menu = None;
                        on_click(this, window, cx);
                    }))
                    .child(Icon::new(icon).size(px(12.5)).text_color(if danger {
                        palette.danger
                    } else {
                        arc.space_accent
                    }))
                    .child(label)
            };

        let mut items: Vec<AnyElement> = Vec::new();
        if is_folder {
            let b1 = bucket.clone();
            let k1 = entry.key.clone();
            items.push(
                item(
                    "ctx-open-folder",
                    IconName::FolderOpen,
                    "Open".to_string(),
                    false,
                    Box::new(move |this, window, cx| {
                        this.select_bucket(b1.clone(), k1.clone(), window, cx);
                    }),
                )
                .into_any_element(),
            );
            let b2 = bucket.clone();
            let k2 = entry.key.clone();
            items.push(
                item(
                    "ctx-open-folder-tab",
                    IconName::Plus,
                    "Open in New Tab".to_string(),
                    false,
                    Box::new(move |this, window, cx| {
                        this.create_tab(Some(b2.clone()), k2.clone(), window, cx);
                    }),
                )
                .into_any_element(),
            );
            let b3 = bucket.clone();
            let k3 = entry.key.clone();
            items.push(
                item(
                    "ctx-pin-folder",
                    IconName::Pin,
                    "Pin Prefix / Bookmark".to_string(),
                    false,
                    Box::new(move |this, _, cx| {
                        this.pin_bookmark(b3.clone(), k3.clone(), cx);
                    }),
                )
                .into_any_element(),
            );
        } else {
            let dl_label = if selected_count > 1 {
                format!("Download ({selected_count})")
            } else {
                "Download".to_string()
            };
            items.push(
                item(
                    "ctx-download",
                    IconName::Download,
                    dl_label,
                    false,
                    Box::new(|this, _, cx| {
                        this.download_selected(cx);
                    }),
                )
                .into_any_element(),
            );
            let bm = bucket.clone();
            let km = entry.key.clone();
            let nm = entry.display_name.clone();
            items.push(
                item(
                    "ctx-move",
                    IconName::ArrowRight,
                    "Rename / Move…".to_string(),
                    false,
                    Box::new(move |this, window, cx| {
                        this.open_move_modal(bm.clone(), km.clone(), nm.clone(), window, cx);
                    }),
                )
                .into_any_element(),
            );
            let bp = bucket.clone();
            let kp = entry.key.clone();
            let np = entry.display_name.clone();
            items.push(
                item(
                    "ctx-presign",
                    IconName::Link,
                    "Generate Presigned URL…".to_string(),
                    false,
                    Box::new(move |this, _, cx| {
                        this.open_presign_modal(bp.clone(), kp.clone(), np.clone(), cx);
                    }),
                )
                .into_any_element(),
            );
        }

        let bs3 = bucket.clone();
        let ks3 = entry.key.clone();
        items.push(
            item(
                "ctx-copy-s3",
                IconName::Copy,
                "Copy s3:// URI".to_string(),
                false,
                Box::new(move |this, _, cx| {
                    let uri = S3Uri {
                        bucket: bs3.clone(),
                        key: ks3.clone(),
                    }
                    .format_uri();
                    cx.write_to_clipboard(ClipboardItem::new_string(uri));
                    this.status_note = Some("Copied s3:// URI.".to_string());
                    cx.notify();
                }),
            )
            .into_any_element(),
        );
        let bh = bucket;
        let kh = entry.key.clone();
        items.push(
            item(
                "ctx-copy-https",
                IconName::ExternalLink,
                "Copy HTTPS URL".to_string(),
                false,
                Box::new(move |this, _, cx| {
                    if let Some(space) = this.active_space() {
                        let url = object_https_url(space, &bh, &kh);
                        cx.write_to_clipboard(ClipboardItem::new_string(url));
                        this.status_note = Some("Copied HTTPS URL.".to_string());
                        cx.notify();
                    }
                }),
            )
            .into_any_element(),
        );
        let kdel = entry.key;
        let del_label = if selected_count > 1 {
            format!("Delete ({selected_count})")
        } else {
            "Delete".to_string()
        };
        items.push(
            item(
                "ctx-delete",
                IconName::Trash,
                del_label,
                true,
                Box::new(move |this, window, cx| {
                    let keys: Vec<String> = this
                        .active_tab()
                        .map(|t| t.selected_keys.iter().cloned().collect::<Vec<String>>())
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| vec![kdel.clone()]);
                    this.request_confirmation(
                        MutationAction::Delete,
                        PendingConfirmationKind::Delete { keys },
                        window,
                        cx,
                    );
                }),
            )
            .into_any_element(),
        );

        div()
            .id("row-context-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.row_context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.row_context_menu = None;
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .id("row-context-card")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(212.0))
                    .p(px(5.0))
                    .gap(px(1.0))
                    .rounded(px(9.0))
                    .bg(palette.modal_bg)
                    .border_1()
                    .border_color(palette.card_border)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(items),
            )
            .into_any_element()
    }

    fn render_onboarding_top_chrome(
        &self,
        arc: ArcSpaceTheme,
        palette: StudioPalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.view_mode == WorkspaceView::Settings {
            return render_app_title_bar(
                "peti-onboarding-settings",
                IconName::ChevronLeft,
                &self.app_icon,
                "Settings",
                arc,
                palette,
                window,
                cx,
                cx.listener(|this, _, _, cx| this.close_settings(cx)),
            );
        }

        h_flex()
            .id("peti-onboarding-top-chrome")
            .w_full()
            .h(px(ARC_COLLAPSED_CHROME_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .bg(transparent_black())
            .child(
                h_flex()
                    .id("peti-onboarding-drag-region")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl(px(12.0))
                    .items_center()
                    .gap(px(8.0))
                    .window_control_area(WindowControlArea::Drag)
                    .child(img(self.app_icon.clone()).size(px(16.0)).rounded(px(4.0)))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(arc.chrome_text_secondary)
                            .truncate()
                            .child("Peti"),
                    ),
            )
            .child(
                div()
                    .id("peti-onboarding-settings-btn")
                    .size(px(28.0))
                    .flex_shrink_0()
                    .mr(px(4.0))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(arc.tab_hover_bg))
                    .active(|s| s.bg(arc.dock_active_bg))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.view_mode = WorkspaceView::Settings;
                        cx.notify();
                    }))
                    .child(
                        Icon::new(IconName::Settings)
                            .size(px(14.5))
                            .text_color(arc.chrome_text_secondary),
                    ),
            )
            .child(render_window_controls(
                "peti-onboarding",
                arc.chrome_text_secondary,
                arc.tab_hover_bg,
                arc.dock_active_bg,
                arc.chrome_text,
                window,
                cx,
            ))
            .into_any_element()
    }

    fn render_settings_canvas(
        &self,
        arc: ArcSpaceTheme,
        palette: StudioPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let db_path = self
            .storage
            .db_path()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from(":memory:"));

        render_settings_page(
            &self.settings_page,
            self.theme_pref,
            self.check_for_updates,
            &self.update,
            &db_path,
            arc,
            palette,
            window,
            cx,
        )
    }

    fn persist_window_placement_if_changed(&mut self, window: &Window, cx: &App) {
        let (mode, bounds) = match window.window_bounds() {
            gpui_kit::WindowBounds::Windowed(b) => (WindowMode::Windowed, b),
            gpui_kit::WindowBounds::Maximized(b) => (WindowMode::Maximized, b),
            gpui_kit::WindowBounds::Fullscreen(b) => (WindowMode::Fullscreen, b),
        };
        let display_uuid = window
            .display(cx)
            .and_then(|d| d.uuid().ok().map(|u| u.to_string()));
        let next = WindowPlacementState {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
            mode,
            display_uuid,
        };
        if self.last_placement.as_ref() != Some(&next) {
            let _ = self.storage.save_window_placement(&next);
            self.last_placement = Some(next);
        }
    }
}

fn load_or_create_tabs(storage: &Storage, space_id: &str) -> (Vec<TabState>, Option<String>) {
    let saved = storage.list_tabs_for_space(space_id).unwrap_or_default();
    if saved.is_empty() {
        let tab = TabState::new(space_id.to_string(), None, String::new());
        let active_id = tab.id.clone();
        let _ = storage.save_tabs_for_space(space_id, &[tab.to_browse_tab(0, true)]);
        return (vec![tab], Some(active_id));
    }
    let active_id = saved
        .iter()
        .find(|t| t.is_active)
        .or_else(|| saved.first())
        .map(|t| t.id.clone());
    let tabs = saved.into_iter().map(TabState::from_browse_tab).collect();
    (tabs, active_id)
}

fn friendly_s3_unavail(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("accessdenied") || lower.contains("403") || lower.contains("forbidden") {
        "Access denied or insufficient IAM permission.".to_string()
    } else if lower.contains("notimplemented") || lower.contains("unsupported") {
        "Not supported by this S3 endpoint.".to_string()
    } else if lower.contains("nosuchtagging") {
        "No tags assigned.".to_string()
    } else {
        format!("Unavailable: {raw}")
    }
}

impl Render for PetiView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.persist_window_placement_if_changed(window, cx);
        let space_color = self.active_space_color().to_string();
        let arc = ArcSpaceTheme::for_window(&space_color, self.theme_pref, window);
        let palette = StudioPalette::for_window(self.theme_pref, window);

        let is_onboarding = self.spaces.is_empty();
        let show_docked_rail = !is_onboarding && self.rail_open;
        let allow_rail_peek = !is_onboarding && !self.rail_open;

        let top_chrome = if is_onboarding {
            self.render_onboarding_top_chrome(arc, palette, window, cx)
        } else {
            render_arc_studio_top_chrome(
                "Peti",
                self.rail_open,
                &self.app_icon,
                None,
                arc,
                window,
                cx,
                cx.listener(|this, _, _, cx| this.toggle_rail(cx)),
                cx.listener(|this, _, window, cx| {
                    this.open_command_palette(window, cx);
                }),
            )
        };

        let canvas_content = match self.view_mode {
            WorkspaceView::Browser => self.render_browser_canvas(arc, palette, cx),
            WorkspaceView::Settings => self.render_settings_canvas(arc, palette, window, cx),
        };

        let peek_overlay = if allow_rail_peek {
            self.rail_peek
                .sample_overlay_render(show_docked_rail, window, cx)
        } else {
            None
        };

        let docked_rail = if show_docked_rail {
            Some(self.render_rail(arc, palette, None, window, cx))
        } else {
            None
        };

        let overlay_rail = if allow_rail_peek {
            peek_overlay.map(|peek| self.render_rail(arc, palette, Some(peek), window, cx))
        } else {
            None
        };

        let ctx_menu_el = self
            .row_context_menu
            .as_ref()
            .map(|m| self.render_row_context_menu(m, arc, palette, cx));

        let modal_el = self.space_modal.as_ref().map(|modal| {
            render_space_modal(modal, arc, palette, cx, |this, action, window, cx| {
                this.handle_space_modal_action(action, window, cx);
            })
        });

        let confirm_el = self.confirm_modal.as_ref().map(|modal| {
            let entity = cx.entity().clone();
            render_confirm_modal(modal, palette, cx, move |action, window, cx| {
                entity.update(cx, |view, cx| {
                    view.handle_confirm_modal_action(action, window, cx)
                });
            })
        });

        let presign_el = self.presign_modal.as_ref().map(|modal| {
            let entity = cx.entity().clone();
            render_presign_modal(modal, arc, palette, cx, move |action, _window, cx| {
                entity.update(cx, |view, cx| view.handle_presign_modal_action(action, cx));
            })
        });

        let move_el = self.move_modal.as_ref().map(|modal| {
            let entity = cx.entity().clone();
            render_move_modal(modal, arc, palette, cx, move |action, window, cx| {
                entity.update(cx, |view, cx| {
                    view.handle_move_modal_action(action, window, cx)
                });
            })
        });

        let palette_el = self.palette.as_ref().map(|pal| {
            let items = self.current_palette_items(cx);
            let sections: Vec<_> = items.iter().map(|i| i.section).collect();
            let items_for_key = items.clone();
            let e_sel = cx.entity().clone();
            let e_key = cx.entity().clone();
            let e_dis = cx.entity().clone();
            render_command_palette(
                pal,
                &items,
                arc,
                palette,
                move |action, window, cx| {
                    e_sel.update(cx, |view, cx| {
                        view.execute_palette_action(action, window, cx)
                    });
                },
                move |ev, window, cx| {
                    let key = ev.keystroke.key.as_str();
                    e_key.update(cx, |view, cx| match key {
                        "escape" => {
                            view.close_command_palette(window, cx);
                            cx.stop_propagation();
                        }
                        "down" => {
                            if let Some(p) = &mut view.palette {
                                p.move_selection(1, items_for_key.len(), &sections);
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }
                        "up" => {
                            if let Some(p) = &mut view.palette {
                                p.move_selection(-1, items_for_key.len(), &sections);
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }
                        "enter" => {
                            if let Some(p) = &view.palette
                                && let Some(item) = items_for_key.get(p.selected_idx)
                            {
                                let action = item.action.clone();
                                view.execute_palette_action(action, window, cx);
                            }
                            cx.stop_propagation();
                        }
                        _ => {}
                    });
                },
                move |_, window, cx| {
                    e_dis.update(cx, |view, cx| view.close_command_palette(window, cx));
                },
            )
        });

        div()
            .id("peti-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev, window, cx| {
                this.handle_root_key_down(ev, window, cx);
            }))
            .relative()
            .size_full()
            .bg(arc.frame_bg)
            .flex()
            .flex_row()
            .overflow_hidden()
            .when_some(docked_rail, |root, rail| root.child(rail))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(top_chrome)
                    .child(render_rounded_canvas(show_docked_rail, arc, canvas_content)),
            )
            .when(allow_rail_peek, |root| {
                root.child(render_rail_peek_trigger(
                    cx.listener(|this, hovered: &bool, _, cx| {
                        let allow = !this.spaces.is_empty() && !this.rail_open;
                        let eff = if *hovered {
                            this.rail_peek.on_trigger_enter(allow, Instant::now())
                        } else {
                            this.rail_peek.on_trigger_exit(false)
                        };
                        this.handle_rail_peek_effect(eff, cx);
                    }),
                    cx.listener(|this, _, _, cx| {
                        let allow = !this.spaces.is_empty() && !this.rail_open;
                        let eff = this.rail_peek.on_trigger_move(allow, Instant::now());
                        this.handle_rail_peek_effect(eff, cx);
                    }),
                ))
            })
            .when_some(overlay_rail, |root, rail| root.child(rail))
            .when_some(ctx_menu_el, |root, m| root.child(m))
            .when_some(modal_el, |root, m| root.child(m))
            .when_some(confirm_el, |root, m| root.child(m))
            .when_some(presign_el, |root, m| root.child(m))
            .when_some(move_el, |root, m| root.child(m))
            .when_some(palette_el, |root, m| root.child(m))
            .when(self.update.banner_visible(), |root| {
                root.child(render_update_banner(&self.update, palette, cx))
            })
    }
}
