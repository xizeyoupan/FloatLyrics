pub mod lyrics;
pub mod protocol;
pub mod settings;
pub mod transport;

use crate::lyrics::{LyricsPayload, LyricsService};
use crate::protocol::{
    ConnectionStatus, PlaybackSnapshot, PlaybackStateEvent, ServerMessage, SourceApp,
};
use crate::settings::{load_settings, save_settings, AppSettings};
use crate::transport::bt_server::{spawn_bt_supervisor, BtServerHandle, BT_SERVICE_UUID_STR};
use crate::transport::discovery::{
    build_connect_uri, collect_sorted_lan_ipv4s, render_qr_svg, MdnsAdvertiser,
};
use crate::transport::ws_server::start_ws_server;
use crate::transport::TransportEvent;
use serde::Serialize;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State, Theme, WindowEvent,
};
use tokio::sync::{broadcast, mpsc, RwLock};
use tracing::{error, info, warn};

#[derive(Debug, Clone, Serialize)]
pub struct InitialStatePayload {
    pub settings: AppSettings,
    pub playback: Option<PlaybackStateEvent>,
    pub lyrics: LyricsPayload,
    pub connection: ConnectionStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct QrConnectInfo {
    pub host: String,
    pub port: u16,
    pub payload: String,
    pub svg: String,
}

#[derive(Clone)]
pub struct TrayControls {
    pub lock_item: CheckMenuItem<tauri::Wry>,
    pub translation_item: CheckMenuItem<tauri::Wry>,
    pub track_info_item: CheckMenuItem<tauri::Wry>,
    pub overlay_item: CheckMenuItem<tauri::Wry>,
}

pub struct AppState {
    pub settings: RwLock<AppSettings>,
    pub settings_path: PathBuf,
    pub playback: RwLock<Option<PlaybackStateEvent>>,
    pub lyrics: RwLock<LyricsPayload>,
    pub connection: RwLock<ConnectionStatus>,
    pub active_clients: RwLock<HashSet<u64>>,
    pub lyrics_service: Arc<LyricsService>,
    pub transport_tx: mpsc::Sender<TransportEvent>,
    pub ws_outbound: RwLock<Option<broadcast::Sender<ServerMessage>>>,
    pub current_track_key: RwLock<String>,
    pub fetch_generation: AtomicU64,
    pub tray_controls: Mutex<Option<TrayControls>>,
    pub mdns_advertiser: Mutex<Option<MdnsAdvertiser>>,
    pub bt_server: Mutex<Option<BtServerHandle>>,
}

fn collect_local_ipv4s() -> Vec<String> {
    collect_sorted_lan_ipv4s()
}

fn sync_tray_checks(state: &AppState, settings: &AppSettings) {
    if let Ok(guard) = state.tray_controls.lock() {
        if let Some(controls) = guard.as_ref() {
            let _ = controls.lock_item.set_checked(settings.locked);
            let _ = controls.translation_item.set_checked(settings.show_translation);
            let _ = controls.track_info_item.set_checked(settings.show_track_info);
            let _ = controls.overlay_item.set_checked(settings.overlay_visible);
        }
    }
}

fn apply_theme_settings(app: &AppHandle, settings: &AppSettings) {
    let theme = match settings.theme_mode.as_str() {
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    };
    if let Some(settings_win) = app.get_webview_window("settings") {
        let _ = settings_win.set_theme(theme);
    }
    if let Some(overlay_win) = app.get_webview_window("overlay") {
        let _ = overlay_win.set_theme(theme);
    }
}

fn apply_overlay_window_settings(app: &AppHandle, settings: &AppSettings) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.set_ignore_cursor_events(settings.locked);
        if settings.overlay_visible {
            let _ = overlay.show();
        } else {
            let _ = overlay.hide();
        }
    }
    apply_theme_settings(app, settings);
}

fn show_settings_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

async fn apply_and_persist_settings(
    app: &AppHandle,
    state: &AppState,
    new_settings: AppSettings,
) -> Result<AppSettings, String> {
    let theme_mode = match new_settings.theme_mode.as_str() {
        "light" => "light".to_string(),
        "dark" => "dark".to_string(),
        _ => "system".to_string(),
    };
    let sanitized = AppSettings {
        font_size: new_settings.font_size.clamp(16, 64),
        translation_font_size: new_settings.translation_font_size.clamp(12, 40),
        opacity: new_settings.opacity.clamp(0.2, 1.0),
        overlay_bg_opacity: new_settings.overlay_bg_opacity.clamp(0.0, 0.95),
        lyric_offset_ms: new_settings.lyric_offset_ms.clamp(-10_000, 10_000),
        theme_mode,
        ..new_settings
    };

    {
        let mut guard = state.settings.write().await;
        *guard = sanitized.clone();
    }

    save_settings(&state.settings_path, &sanitized)?;
    apply_overlay_window_settings(app, &sanitized);
    sync_tray_checks(state, &sanitized);
    let _ = app.emit("settings-updated", &sanitized);

    Ok(sanitized)
}

#[tauri::command]
async fn get_initial_state(state: State<'_, Arc<AppState>>) -> Result<InitialStatePayload, String> {
    let settings = state.settings.read().await.clone();
    let playback = state.playback.read().await.clone();
    let lyrics = state.lyrics.read().await.clone();
    let mut connection = state.connection.read().await.clone();
    connection.local_ips = collect_local_ipv4s();

    Ok(InitialStatePayload {
        settings,
        playback,
        lyrics,
        connection,
    })
}

#[tauri::command]
async fn update_settings(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    apply_and_persist_settings(&app, &state, settings).await
}

#[tauri::command]
async fn set_locked(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    locked: bool,
) -> Result<AppSettings, String> {
    let mut current = state.settings.read().await.clone();
    current.locked = locked;
    apply_and_persist_settings(&app, &state, current).await
}

#[tauri::command]
async fn open_settings_window(app: AppHandle) -> Result<(), String> {
    show_settings_window(&app);
    Ok(())
}

#[tauri::command]
async fn reset_overlay_position(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.set_size(PhysicalSize::new(820u32, 150u32));
        let _ = overlay.center();
        let _ = overlay.show();
    }
    let mut current = state.settings.read().await.clone();
    current.window_x = None;
    current.window_y = None;
    current.window_width = Some(820);
    current.window_height = Some(150);
    current.overlay_visible = true;
    current.locked = false;
    let _ = apply_and_persist_settings(&app, &state, current).await?;
    Ok(())
}

#[tauri::command]
async fn simulate_playback(
    state: State<'_, Arc<AppState>>,
    source: SourceApp,
    title: String,
    artist: String,
    duration_ms: u64,
) -> Result<(), String> {
    let package_name = match source {
        SourceApp::QqMusic => "com.tencent.qqmusic",
        SourceApp::Netease => "com.netease.cloudmusic",
        SourceApp::Other => "com.demo.player",
    }
    .to_string();

    let snapshot = PlaybackSnapshot {
        source,
        package_name,
        title,
        artist,
        album: String::new(),
        duration_ms,
        position_ms: 0,
        playback_speed: 1.0,
        is_playing: true,
        sent_at_ms: 0,
    };

    state
        .transport_tx
        .send(TransportEvent::Playback(snapshot))
        .await
        .map_err(|e| format!("failed to send simulated playback: {e}"))
}

#[tauri::command]
async fn clear_playback(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state
        .transport_tx
        .send(TransportEvent::Cleared)
        .await
        .map_err(|e| format!("failed to send cleared event: {e}"))
}

#[tauri::command]
async fn get_connection_status(
    state: State<'_, Arc<AppState>>,
) -> Result<ConnectionStatus, String> {
    let mut status = state.connection.read().await.clone();
    status.local_ips = collect_local_ipv4s();
    Ok(status)
}

#[tauri::command]
async fn get_connect_qr(
    state: State<'_, Arc<AppState>>,
    host: Option<String>,
) -> Result<QrConnectInfo, String> {
    let port = state.connection.read().await.listening_port;
    let resolved_host = host
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .or_else(|| collect_local_ipv4s().into_iter().next())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let payload = build_connect_uri(&resolved_host, port);
    let svg = render_qr_svg(&payload)?;
    Ok(QrConnectInfo {
        host: resolved_host,
        port,
        payload,
        svg,
    })
}

#[tauri::command]
async fn restart_bt_server(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    if let Ok(guard) = state.bt_server.lock() {
        if let Some(handle) = guard.as_ref() {
            handle.restart();
        }
    }
    Ok(())
}

async fn emit_connection_status(app: &AppHandle, state: &AppState) {
    let mut status = state.connection.read().await.clone();
    status.local_ips = collect_local_ipv4s();
    let _ = app.emit("connection-updated", &status);
}

async fn run_transport_loop(
    app: AppHandle,
    state: Arc<AppState>,
    mut rx: mpsc::Receiver<TransportEvent>,
) {
    while let Some(event) = rx.recv().await {
        match event {
            TransportEvent::ClientConnected { client_id } => {
                let count = {
                    let mut clients = state.active_clients.write().await;
                    clients.insert(client_id);
                    clients.len()
                };
                {
                    let mut conn = state.connection.write().await;
                    conn.connected_clients = count;
                }
                emit_connection_status(&app, &state).await;
            }
            TransportEvent::ClientIdentified { device_name } => {
                {
                    let mut conn = state.connection.write().await;
                    conn.last_device_name = Some(device_name);
                }
                emit_connection_status(&app, &state).await;
            }
            TransportEvent::ClientDisconnected { client_id } => {
                let count = {
                    let mut clients = state.active_clients.write().await;
                    clients.remove(&client_id);
                    clients.len()
                };
                {
                    let mut conn = state.connection.write().await;
                    conn.connected_clients = count;
                }
                emit_connection_status(&app, &state).await;
            }
            TransportEvent::Cleared => {
                state.fetch_generation.fetch_add(1, Ordering::SeqCst);
                *state.current_track_key.write().await = String::new();
                *state.playback.write().await = None;
                let idle = LyricsPayload::idle();
                *state.lyrics.write().await = idle.clone();
                let _ = app.emit("playback-updated", Option::<PlaybackStateEvent>::None);
                let _ = app.emit("lyrics-updated", &idle);
            }
            TransportEvent::Playback(snapshot) => {
                let track_key = snapshot.track_key();
                let event_payload = PlaybackStateEvent::from(snapshot.clone());
                *state.playback.write().await = Some(event_payload.clone());
                let _ = app.emit("playback-updated", &event_payload);

                let should_fetch = {
                    let mut current_key = state.current_track_key.write().await;
                    if *current_key != track_key {
                        *current_key = track_key.clone();
                        true
                    } else {
                        false
                    }
                };

                if should_fetch {
                    let gen = state.fetch_generation.fetch_add(1, Ordering::SeqCst) + 1;
                    let loading = LyricsPayload::loading(track_key);
                    *state.lyrics.write().await = loading.clone();
                    let _ = app.emit("lyrics-updated", &loading);

                    let app_clone = app.clone();
                    let state_clone = state.clone();
                    tauri::async_runtime::spawn(async move {
                        let resolved = state_clone
                            .lyrics_service
                            .resolve_for_playback(&snapshot)
                            .await;
                        if state_clone.fetch_generation.load(Ordering::SeqCst) != gen {
                            return;
                        }
                        *state_clone.lyrics.write().await = resolved.clone();
                        let _ = app_clone.emit("lyrics-updated", &resolved);

                        if let Some(outbound) = state_clone.ws_outbound.read().await.as_ref() {
                            let _ = outbound.send(ServerMessage::Ack {
                                matched_source: resolved.matched_source,
                                has_lyrics: !resolved.lines.is_empty(),
                                has_translation: resolved.has_translation,
                            });
                        }
                    });
                }
            }
        }
    }
}

fn setup_tray(app: &AppHandle, state: Arc<AppState>, initial: &AppSettings) -> tauri::Result<()> {
    let lock_item = CheckMenuItem::with_id(
        app,
        "toggle_lock",
        "锁定悬浮窗 (鼠标穿透)",
        true,
        initial.locked,
        None::<&str>,
    )?;
    let translation_item = CheckMenuItem::with_id(
        app,
        "toggle_translation",
        "显示翻译歌词",
        true,
        initial.show_translation,
        None::<&str>,
    )?;
    let track_info_item = CheckMenuItem::with_id(
        app,
        "toggle_track_info",
        "显示曲名/歌手",
        true,
        initial.show_track_info,
        None::<&str>,
    )?;
    let overlay_item = CheckMenuItem::with_id(
        app,
        "toggle_overlay",
        "显示悬浮窗",
        true,
        initial.overlay_visible,
        None::<&str>,
    )?;
    let open_settings_item = MenuItem::with_id(app, "open_settings", "打开设置", true, None::<&str>)?;
    let reset_pos_item = MenuItem::with_id(app, "reset_pos", "重置悬浮窗位置", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;

    let menu = Menu::with_items(
        app,
        &[
            &lock_item,
            &translation_item,
            &track_info_item,
            &overlay_item,
            &sep1,
            &open_settings_item,
            &reset_pos_item,
            &sep2,
            &quit_item,
        ],
    )?;

    if let Ok(mut guard) = state.tray_controls.lock() {
        *guard = Some(TrayControls {
            lock_item,
            translation_item,
            track_info_item,
            overlay_item,
        });
    }

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip("Lyrics Hover")
        .show_menu_on_left_click(false);

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    let state_for_menu = state.clone();
    builder
        .on_menu_event(move |app, event| {
            let id = event.id().as_ref();
            let state_clone = state_for_menu.clone();
            let app_clone = app.clone();
            match id {
                "toggle_lock" => {
                    tauri::async_runtime::spawn(async move {
                        let mut s = state_clone.settings.read().await.clone();
                        s.locked = !s.locked;
                        let _ = apply_and_persist_settings(&app_clone, &state_clone, s).await;
                    });
                }
                "toggle_translation" => {
                    tauri::async_runtime::spawn(async move {
                        let mut s = state_clone.settings.read().await.clone();
                        s.show_translation = !s.show_translation;
                        let _ = apply_and_persist_settings(&app_clone, &state_clone, s).await;
                    });
                }
                "toggle_track_info" => {
                    tauri::async_runtime::spawn(async move {
                        let mut s = state_clone.settings.read().await.clone();
                        s.show_track_info = !s.show_track_info;
                        let _ = apply_and_persist_settings(&app_clone, &state_clone, s).await;
                    });
                }
                "toggle_overlay" => {
                    tauri::async_runtime::spawn(async move {
                        let mut s = state_clone.settings.read().await.clone();
                        s.overlay_visible = !s.overlay_visible;
                        let _ = apply_and_persist_settings(&app_clone, &state_clone, s).await;
                    });
                }
                "open_settings" => {
                    show_settings_window(app);
                }
                "reset_pos" => {
                    tauri::async_runtime::spawn(async move {
                        if let Some(overlay) = app_clone.get_webview_window("overlay") {
                            let _ = overlay.set_size(PhysicalSize::new(820u32, 150u32));
                            let _ = overlay.center();
                            let _ = overlay.show();
                        }
                        let mut s = state_clone.settings.read().await.clone();
                        s.window_x = None;
                        s.window_y = None;
                        s.overlay_visible = true;
                        s.locked = false;
                        let _ = apply_and_persist_settings(&app_clone, &state_clone, s).await;
                    });
                }
                "quit" => {
                    app.exit(0);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_settings_window(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    tauri::Builder::default()
        .setup(|app| {
            let config_dir = app
                .path()
                .app_config_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("lyrics-hover"));
            let cache_dir = app
                .path()
                .app_cache_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("lyrics-hover-cache"));

            let settings_path = config_dir.join("settings.json");
            let initial_settings = load_settings(&settings_path);
            let cache_path = cache_dir.join("lyrics_cache.json");

            let (transport_tx, transport_rx) = mpsc::channel::<TransportEvent>(128);
            let (outbound_tx, _) = broadcast::channel::<ServerMessage>(64);

            let initial_conn = ConnectionStatus {
                listening_port: initial_settings.ws_port,
                local_ips: collect_local_ipv4s(),
                connected_clients: 0,
                last_device_name: None,
                ws_running: false,
                mdns_running: false,
                mdns_service_name: None,
                bt_running: false,
                bt_service_uuid: BT_SERVICE_UUID_STR.to_string(),
                bt_error: None,
            };

            let state = Arc::new(AppState {
                settings: RwLock::new(initial_settings.clone()),
                settings_path,
                playback: RwLock::new(None),
                lyrics: RwLock::new(LyricsPayload::idle()),
                connection: RwLock::new(initial_conn),
                active_clients: RwLock::new(HashSet::new()),
                lyrics_service: Arc::new(LyricsService::new(cache_path)),
                transport_tx: transport_tx.clone(),
                ws_outbound: RwLock::new(Some(outbound_tx.clone())),
                current_track_key: RwLock::new(String::new()),
                fetch_generation: AtomicU64::new(0),
                tray_controls: Mutex::new(None),
                mdns_advertiser: Mutex::new(None),
                bt_server: Mutex::new(None),
            });

            app.manage(state.clone());

            if let Some(overlay) = app.get_webview_window("overlay") {
                if let (Some(w), Some(h)) =
                    (initial_settings.window_width, initial_settings.window_height)
                {
                    if w >= 320 && h >= 80 {
                        let _ = overlay.set_size(PhysicalSize::new(w, h));
                    }
                }
                if let (Some(x), Some(y)) = (initial_settings.window_x, initial_settings.window_y) {
                    if x > -10_000 && y > -10_000 {
                        let _ = overlay.set_position(PhysicalPosition::new(x, y));
                    }
                }
                apply_overlay_window_settings(app.handle(), &initial_settings);
            }

            if let Err(err) = setup_tray(app.handle(), state.clone(), &initial_settings) {
                warn!("Failed to setup system tray: {err}");
            }

            let app_handle = app.handle().clone();
            let state_for_ws = state.clone();
            let ws_port = initial_settings.ws_port;
            let transport_tx_bt = transport_tx.clone();
            let outbound_tx_ws = outbound_tx.clone();
            let outbound_tx_bt = outbound_tx.clone();
            tauri::async_runtime::spawn(async move {
                match start_ws_server(ws_port, transport_tx, outbound_tx_ws).await {
                    Ok(()) => {
                        let (mdns_ok, mdns_name) = match MdnsAdvertiser::start(ws_port) {
                            Ok((adv, name)) => {
                                if let Ok(mut guard) = state_for_ws.mdns_advertiser.lock() {
                                    *guard = Some(adv);
                                }
                                (true, Some(name))
                            }
                            Err(err) => {
                                warn!("Failed to start mDNS advertiser: {err}");
                                (false, None)
                            }
                        };
                        {
                            let mut conn = state_for_ws.connection.write().await;
                            conn.ws_running = true;
                            conn.mdns_running = mdns_ok;
                            conn.mdns_service_name = mdns_name;
                        }
                        emit_connection_status(&app_handle, &state_for_ws).await;
                        info!("WebSocket server ready on port {ws_port}");
                    }
                    Err(err) => {
                        error!("{err}");
                    }
                }
            });

            let app_handle_bt = app.handle().clone();
            let state_for_bt = state.clone();
            let state_for_bt_cb = state.clone();
            let app_handle_bt_cb = app_handle_bt.clone();
            match spawn_bt_supervisor(transport_tx_bt, outbound_tx_bt, move |running, err| {
                let app_emit = app_handle_bt_cb.clone();
                let st = state_for_bt_cb.clone();
                tauri::async_runtime::spawn(async move {
                    {
                        let mut conn = st.connection.write().await;
                        conn.bt_running = running;
                        conn.bt_error = err;
                    }
                    emit_connection_status(&app_emit, &st).await;
                });
            }) {
                Ok(handle) => {
                    if let Ok(mut guard) = state_for_bt.bt_server.lock() {
                        *guard = Some(handle);
                    }
                }
                Err(err) => {
                    warn!("Failed to start Bluetooth supervisor: {err}");
                    let st = state_for_bt.clone();
                    let app_emit = app_handle_bt.clone();
                    tauri::async_runtime::spawn(async move {
                        {
                            let mut conn = st.connection.write().await;
                            conn.bt_running = false;
                            conn.bt_error = Some(err);
                        }
                        emit_connection_status(&app_emit, &st).await;
                    });
                }
            }

            let app_for_loop = app.handle().clone();
            let state_for_loop = state.clone();
            tauri::async_runtime::spawn(async move {
                run_transport_loop(app_for_loop, state_for_loop, transport_rx).await;
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            let label = window.label();
            if label == "settings" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            } else if label == "overlay" {
                let state = window.app_handle().state::<Arc<AppState>>().inner().clone();
                match event {
                    WindowEvent::Moved(pos) => {
                        let x = pos.x;
                        let y = pos.y;
                        if x > -10_000 && y > -10_000 {
                            tauri::async_runtime::spawn(async move {
                                let mut s = state.settings.write().await;
                                s.window_x = Some(x);
                                s.window_y = Some(y);
                                let _ = save_settings(&state.settings_path, &s);
                            });
                        }
                    }
                    WindowEvent::Resized(size) => {
                        let w = size.width;
                        let h = size.height;
                        if w >= 320 && h >= 80 {
                            tauri::async_runtime::spawn(async move {
                                let mut s = state.settings.write().await;
                                s.window_width = Some(w);
                                s.window_height = Some(h);
                                let _ = save_settings(&state.settings_path, &s);
                            });
                        }
                    }
                    _ => {}
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_initial_state,
            update_settings,
            set_locked,
            open_settings_window,
            reset_overlay_position,
            simulate_playback,
            clear_playback,
            get_connection_status,
            get_connect_qr,
            restart_bt_server
        ])
        .run(tauri::generate_context!())
        .expect("error while running Lyrics Hover");
}
