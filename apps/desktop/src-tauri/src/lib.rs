mod daemon_client;

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use split_core::{
    LegacyConfigJson, LocalConfig, NetworkSnapshot, RulesFile, SplitPlan, SplitStatus,
};
use split_ipc::RpcRequest;
#[cfg(windows)]
use split_os_win as platform;
#[cfg(target_os = "macos")]
use split_os_mac as platform;
use platform::start_network_watcher;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_notification::NotificationExt;

struct AppState {
    cached_config: Mutex<LocalConfig>,
    last_status_key: Mutex<String>,
    last_external_alias: Mutex<String>,
    _watcher: Mutex<Option<platform::NetworkWatcherHandle>>,
}

const TRAY_ID: &str = "netsplit-tray";

const ICON_GRAY: &[u8] = include_bytes!("../icons/tray-gray.png");
const ICON_GREEN: &[u8] = include_bytes!("../icons/tray-green.png");
const ICON_YELLOW: &[u8] = include_bytes!("../icons/tray-yellow.png");
const ICON_RED: &[u8] = include_bytes!("../icons/tray-red.png");

fn status_icon_and_tooltip(status: &SplitStatus) -> (&'static [u8], String) {
    match status {
        SplitStatus::Inactive => (ICON_GRAY, "NetSplit：未开启分流".to_string()),
        SplitStatus::Active => (ICON_GREEN, "NetSplit：分流运行中".to_string()),
        SplitStatus::StaleNetworkChanged { reason } => (
            ICON_YELLOW,
            format!("NetSplit：网络已变化（{reason}），点击查看"),
        ),
        SplitStatus::LegacyDetected => (
            ICON_YELLOW,
            "NetSplit：检测到旧版分流脚本记录，点击清理".to_string(),
        ),
        SplitStatus::Error { message } => (ICON_RED, format!("NetSplit：异常（{message}）")),
    }
}

fn update_tray(app: &AppHandle, snapshot: &NetworkSnapshot) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let (bytes, tip) = status_icon_and_tooltip(&snapshot.status);
        if let Ok(img) = Image::from_bytes(bytes) {
            let _ = tray.set_icon(Some(img));
        }
        let _ = tray.set_tooltip(Some(tip));
    }
}

fn show_main_window(app: &AppHandle, route: Option<&str>) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    if let Some(tab) = route {
        let _ = app.emit("navigate", tab);
    }
}

fn local_user_config_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        return std::env::var_os("APPDATA")
            .map(|p| PathBuf::from(p).join("NetSplit").join("ui-config.json"));
    }
    #[cfg(target_os = "macos")]
    {
        return std::env::var_os("HOME").map(|p| {
            PathBuf::from(p)
                .join("Library")
                .join("Application Support")
                .join("NetSplit")
                .join("ui-config.json")
        });
    }
}

fn save_local_ui_fallback(cfg: &LocalConfig) {
    if let Some(path) = local_user_config_path() {
        let _ = split_core::write_json_atomic(&path, cfg);
    }
}

fn load_config_any() -> LocalConfig {
    if let Ok(cfg) = daemon_client::call_daemon::<LocalConfig>(&RpcRequest::GetConfig) {
        return cfg;
    }
    if let Some(path) = local_user_config_path() {
        if path.exists() {
            if let Ok(cfg) = split_core::read_json_file::<LocalConfig>(&path) {
                return cfg;
            }
        }
    }
    daemon_client::get_config_with_fallback()
}

fn normalize_local_config(mut config: LocalConfig) -> Result<LocalConfig, String> {
    config.migrate_in_place();
    if !config.exit_rules.is_empty() {
        config.exit_rules = split_core::validate_exit_rules(&config.exit_rules)
            .map_err(|e| e.to_string())?;
        config.networks = config.all_targets();
    }
    Ok(config)
}

#[tauri::command]
fn get_snapshot(app: AppHandle, state: State<'_, AppState>) -> NetworkSnapshot {
    let cfg = state.cached_config.lock().unwrap().clone();
    let snap = daemon_client::get_snapshot_with_fallback(&cfg);
    update_tray(&app, &snap);
    snap
}

#[tauri::command]
fn get_config(state: State<'_, AppState>) -> LocalConfig {
    let cfg = load_config_any();
    *state.cached_config.lock().unwrap() = cfg.clone();
    cfg
}

#[tauri::command]
fn save_config(state: State<'_, AppState>, config: LocalConfig) -> Result<LocalConfig, String> {
    let normalized = normalize_local_config(config)?;
    let saved = match daemon_client::call_daemon::<LocalConfig>(&RpcRequest::SaveConfig {
        config: normalized.clone(),
    }) {
        Ok(c) => c,
        Err(split_core::SplitError::ServiceUnavailable(_)) => {
            save_local_ui_fallback(&normalized);
            normalized
        }
        Err(e) => return Err(e.to_string()),
    };
    *state.cached_config.lock().unwrap() = saved.clone();
    Ok(saved)
}

#[tauri::command]
fn save_and_apply_split(
    app: AppHandle,
    state: State<'_, AppState>,
    config: LocalConfig,
) -> Result<NetworkSnapshot, String> {
    let normalized = normalize_local_config(config)?;
    let saved = daemon_client::call_daemon::<LocalConfig>(&RpcRequest::SaveConfig {
        config: normalized,
    })
    .map_err(|e| e.to_string())?;
    *state.cached_config.lock().unwrap() = saved;

    let snap = daemon_client::call_daemon::<NetworkSnapshot>(&RpcRequest::ApplySplit)
        .map_err(|e| e.to_string())?;
    *state.last_status_key.lock().unwrap() = format!("{:?}", snap.status);
    update_tray(&app, &snap);
    let _ = app.emit("network-changed", &snap);
    Ok(snap)
}

#[tauri::command]
fn import_rules_smart(
    state: State<'_, AppState>,
    path: String,
) -> Result<LocalConfig, String> {
    let raw = fs::read_to_string(&path).map_err(|e| format!("读取规则文件失败：{e}"))?;
    let cleaned = raw.trim_start_matches('\u{feff}');
    let existing = state.cached_config.lock().unwrap().clone();

    let updated = if let Ok(rules) = serde_json::from_str::<RulesFile>(cleaned) {
        let mut cfg = existing;
        cfg.apply_rules(&rules).map_err(|e| e.to_string())?;
        cfg
    } else if let Ok(legacy) = serde_json::from_str::<LegacyConfigJson>(cleaned) {
        legacy
            .into_local_config(Some(&existing))
            .map_err(|e| e.to_string())?
    } else {
        return Err("无法识别的规则文件格式（支持 NetSplit 规则 JSON 或旧版 config.json）。".to_string());
    };

    save_config(state, updated)
}

#[tauri::command]
fn export_rules_file(
    state: State<'_, AppState>,
    path: String,
    config: Option<LocalConfig>,
) -> Result<String, String> {
    let cfg = match config {
        Some(c) => normalize_local_config(c)?,
        None => state.cached_config.lock().unwrap().clone(),
    };
    let rules = cfg.to_rules_file();
    rules.validate().map_err(|e| e.to_string())?;
    split_core::write_json_atomic(PathBuf::from(&path).as_path(), &rules)
        .map_err(|e| format!("导出规则文件失败：{e}"))?;
    Ok(path)
}

#[tauri::command]
fn preview_plan(
    state: State<'_, AppState>,
    override_config: Option<LocalConfig>,
) -> Result<SplitPlan, String> {
    let cached = state.cached_config.lock().unwrap().clone();
    daemon_client::preview_plan_with_fallback(override_config, &cached).map_err(|e| e.to_string())
}

#[tauri::command]
fn apply_split(app: AppHandle, state: State<'_, AppState>) -> Result<NetworkSnapshot, String> {
    let snap = daemon_client::call_daemon::<NetworkSnapshot>(&RpcRequest::ApplySplit)
        .map_err(|e| e.to_string())?;
    *state.last_status_key.lock().unwrap() = format!("{:?}", snap.status);
    update_tray(&app, &snap);
    let _ = app.emit("network-changed", &snap);
    Ok(snap)
}

#[tauri::command]
fn disable_split(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let val: serde_json::Value =
        daemon_client::call_daemon(&RpcRequest::DisableSplit).map_err(|e| e.to_string())?;
    let msg = val["message"]
        .as_str()
        .unwrap_or("已关闭分流。")
        .to_string();
    let cfg = state.cached_config.lock().unwrap().clone();
    let snap = daemon_client::get_snapshot_with_fallback(&cfg);
    *state.last_status_key.lock().unwrap() = format!("{:?}", snap.status);
    update_tray(&app, &snap);
    let _ = app.emit("network-changed", &snap);
    Ok(msg)
}

#[tauri::command]
fn cleanup_legacy_state(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let val: serde_json::Value = daemon_client::call_daemon(&RpcRequest::CleanupLegacyState)
        .map_err(|e| e.to_string())?;
    let msg = val["message"]
        .as_str()
        .unwrap_or("旧版记录已清理。")
        .to_string();
    let cfg = state.cached_config.lock().unwrap().clone();
    let snap = daemon_client::get_snapshot_with_fallback(&cfg);
    update_tray(&app, &snap);
    let _ = app.emit("network-changed", &snap);
    Ok(msg)
}

#[tauri::command]
fn run_diagnostics(
    internal_targets: Vec<String>,
    external_targets: Vec<String>,
) -> Result<split_core::DiagnosticsResult, String> {
    daemon_client::run_diagnostics_with_fallback(internal_targets, external_targets)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn export_diagnostics_file(path: String) -> Result<String, String> {
    let bundle = daemon_client::export_diagnostics_with_fallback().map_err(|e| e.to_string())?;
    split_core::write_json_atomic(PathBuf::from(&path).as_path(), &bundle)
        .map_err(|e| format!("保存诊断报告失败：{e}"))?;
    Ok(path)
}

#[tauri::command]
fn set_autostart(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> Result<bool, String> {
    let autolaunch = app.autolaunch();
    if enabled {
        let _ = autolaunch.enable();
    } else {
        let _ = autolaunch.disable();
    }
    let mut cfg = state.cached_config.lock().unwrap().clone();
    cfg.auto_start = enabled;
    let _ = save_config(state, cfg);
    Ok(enabled)
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

fn spawn_network_watcher(app: AppHandle) -> Option<platform::NetworkWatcherHandle> {
    let (handle, rx) = start_network_watcher(Duration::from_millis(2500))?;
    std::thread::spawn(move || {
        while rx.recv().is_ok() {
            let state = app.state::<AppState>();
            let cfg = state.cached_config.lock().unwrap().clone();
            let snap = daemon_client::get_snapshot_with_fallback(&cfg);
            update_tray(&app, &snap);
            let _ = app.emit("network-changed", &snap);

            let new_key = format!("{:?}", snap.status);
            let should_notify_stale = {
                let mut prev = state.last_status_key.lock().unwrap();
                if *prev != new_key {
                    *prev = new_key;
                    true
                } else {
                    false
                }
            };

            let cur_ext = snap
                .active_state
                .as_ref()
                .map(|s| s.external_alias.clone())
                .unwrap_or_default();
            let switched_ext = {
                let mut prev_ext = state.last_external_alias.lock().unwrap();
                if !cur_ext.is_empty() && !prev_ext.is_empty() && *prev_ext != cur_ext {
                    let old = prev_ext.clone();
                    *prev_ext = cur_ext.clone();
                    Some((old, cur_ext.clone()))
                } else {
                    *prev_ext = cur_ext.clone();
                    None
                }
            };

            if cfg.notify_on_change {
                if let Some((old, new_alias)) = switched_ext {
                    let _ = app
                        .notification()
                        .builder()
                        .title("NetSplit · 其余流量出口已自动切换")
                        .body(format!("已从「{old}」自动切换至「{new_alias}」。"))
                        .show();
                } else if should_notify_stale {
                    if let SplitStatus::StaleNetworkChanged { reason } = &snap.status {
                        let _ = app
                            .notification()
                            .builder()
                            .title("NetSplit · 检测到网络变化")
                            .body(format!("{reason}。请打开 NetSplit 确认并重新应用分流。"))
                            .show();
                    }
                }
            }
        }
    });
    Some(handle)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let initial_cfg = load_config_any();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app, None);
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .manage(AppState {
            cached_config: Mutex::new(initial_cfg),
            last_status_key: Mutex::new(String::new()),
            last_external_alias: Mutex::new(String::new()),
            _watcher: Mutex::new(None),
        })
        .setup(|app| {
            let open_item = MenuItem::with_id(app, "open", "打开主界面", true, None::<&str>)?;
            let diag_item = MenuItem::with_id(app, "diagnostics", "路由与诊断", true, None::<&str>)?;
            let apply_item =
                MenuItem::with_id(app, "apply", "开启 / 重新应用分流", true, None::<&str>)?;
            let disable_item = MenuItem::with_id(app, "disable", "关闭分流", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let sep2 = PredefinedMenuItem::separator(app)?;

            let menu = Menu::with_items(
                app,
                &[
                    &apply_item,
                    &disable_item,
                    &sep1,
                    &diag_item,
                    &open_item,
                    &sep2,
                    &quit_item,
                ],
            )?;

            let init_icon = Image::from_bytes(ICON_GRAY)?;
            let _tray = TrayIconBuilder::with_id(TRAY_ID)
                .icon(init_icon)
                .tooltip("NetSplit · 网络出口分流工具")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_main_window(app, Some("split")),
                    "diagnostics" => show_main_window(app, Some("diagnostics")),
                    "apply" => {
                        let app_handle = app.clone();
                        std::thread::spawn(move || {
                            match daemon_client::call_daemon::<NetworkSnapshot>(
                                &RpcRequest::ApplySplit,
                            ) {
                                Ok(snap) => {
                                    update_tray(&app_handle, &snap);
                                    let _ = app_handle.emit("network-changed", &snap);
                                    let _ = app_handle
                                        .notification()
                                        .builder()
                                        .title("NetSplit · 分流已生效")
                                        .body("已按当前物理网络出口重新计算并应用分流。")
                                        .show();
                                }
                                Err(err) => {
                                    let _ = app_handle
                                        .notification()
                                        .builder()
                                        .title("NetSplit · 开启分流失败")
                                        .body(err.to_string())
                                        .show();
                                    show_main_window(&app_handle, Some("split"));
                                }
                            }
                        });
                    }
                    "disable" => {
                        let app_handle = app.clone();
                        std::thread::spawn(move || {
                            match daemon_client::call_daemon::<serde_json::Value>(
                                &RpcRequest::DisableSplit,
                            ) {
                                Ok(_) => {
                                    let cfg = app_handle
                                        .state::<AppState>()
                                        .cached_config
                                        .lock()
                                        .unwrap()
                                        .clone();
                                    let snap = daemon_client::get_snapshot_with_fallback(&cfg);
                                    update_tray(&app_handle, &snap);
                                    let _ = app_handle.emit("network-changed", &snap);
                                }
                                Err(err) => {
                                    let _ = app_handle
                                        .notification()
                                        .builder()
                                        .title("NetSplit · 关闭分流失败")
                                        .body(err.to_string())
                                        .show();
                                }
                            }
                        });
                    }
                    "quit" => {
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle(), None);
                    }
                })
                .build(app)?;

            if std::env::args().any(|a| a == "--minimized") {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                }
            }

            let init_handle = app.handle().clone();
            std::thread::spawn(move || {
                let cfg = init_handle
                    .state::<AppState>()
                    .cached_config
                    .lock()
                    .unwrap()
                    .clone();
                let snap = daemon_client::get_snapshot_with_fallback(&cfg);
                *init_handle.state::<AppState>().last_status_key.lock().unwrap() =
                    format!("{:?}", snap.status);
                *init_handle.state::<AppState>().last_external_alias.lock().unwrap() = snap
                    .active_state
                    .as_ref()
                    .map(|s| s.external_alias.clone())
                    .unwrap_or_default();
                update_tray(&init_handle, &snap);
            });

            let watcher_handle = spawn_network_watcher(app.handle().clone());
            *app.state::<AppState>()._watcher.lock().unwrap() = watcher_handle;

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            get_config,
            save_config,
            save_and_apply_split,
            import_rules_smart,
            export_rules_file,
            preview_plan,
            apply_split,
            disable_split,
            cleanup_legacy_state,
            run_diagnostics,
            export_diagnostics_file,
            set_autostart,
            get_autostart,
        ])
        .run(tauri::generate_context!())
        .expect("error while running NetSplit desktop application");
}
