pub mod lyrics;
pub mod protocol;
pub mod settings;
pub mod transport;

use crate::lyrics::{LyricsPayload, LyricsService};
use crate::protocol::{
    ConnectionStatus, ControlAction, PlaybackSnapshot, PlaybackStateEvent, ServerMessage, SourceApp,
};
use crate::settings::{clear_settings, load_settings, save_settings, AppSettings};
use crate::transport::bt_server::{spawn_bt_supervisor, BtServerHandle, BT_SERVICE_UUID_STR};
use crate::transport::discovery::{
    build_connect_uri, collect_sorted_lan_ipv4s, render_qr_svg, MdnsAdvertiser,
};
use crate::transport::ws_server::start_ws_server;
use crate::transport::TransportEvent;
use serde::Serialize;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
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

#[derive(Debug, Clone)]
pub struct PendingSeekGuard {
    pub track_key: String,
    pub target_ms: u64,
    pub prev_ms: u64,
    pub expect_playing: bool,
    pub expires_at: Instant,
}

#[derive(Debug, Clone)]
pub struct PendingVolumeGuard {
    pub target_volume: u32,
    pub max_volume: u32,
    pub expires_at: Instant,
}

impl PendingVolumeGuard {
    pub fn reconcile(
        slot: &mut Option<Self>,
        incoming_volume: &mut Option<u32>,
        incoming_max_volume: Option<u32>,
        now: Instant,
    ) {
        if let Some(guard) = slot.as_ref() {
            let incoming_max = incoming_max_volume.filter(|&m| m > 0);
            if now >= guard.expires_at || incoming_max != Some(guard.max_volume) {
                *slot = None;
            } else if *incoming_volume == Some(guard.target_volume) {
                *slot = None;
            } else if incoming_volume.is_some() {
                *incoming_volume = Some(guard.target_volume);
            }
        }
    }
}

pub struct AppState {
    pub settings: RwLock<AppSettings>,
    pub playback: RwLock<Option<PlaybackStateEvent>>,
    pub lyrics: RwLock<LyricsPayload>,
    pub connection: RwLock<ConnectionStatus>,
    pub active_clients: RwLock<HashSet<u64>>,
    pub lyrics_service: Arc<LyricsService>,
    pub transport_tx: mpsc::Sender<TransportEvent>,
    pub ws_outbound: RwLock<Option<broadcast::Sender<ServerMessage>>>,
    pub pending_seek: RwLock<Option<PendingSeekGuard>>,
    pub pending_volume: RwLock<Option<PendingVolumeGuard>>,
    pub current_track_key: RwLock<String>,
    pub fetch_generation: AtomicU64,
    pub tray_controls: Mutex<Option<TrayControls>>,
    pub mdns_advertiser: Mutex<Option<MdnsAdvertiser>>,
    pub bt_server: Mutex<Option<BtServerHandle>>,
    pub overlay_locked: AtomicBool,
    pub overlay_frame_active: AtomicBool,
    pub overlay_last_geom_ms: AtomicU64,
    pub overlay_frame_gen: AtomicU64,
    pub overlay_frame_monitor: Mutex<bool>,
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(windows)]
fn is_mouse_button_down() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(vkey: i32) -> i16;
    }
    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    unsafe { GetAsyncKeyState(VK_LBUTTON) < 0 || GetAsyncKeyState(VK_RBUTTON) < 0 }
}

#[cfg(not(windows))]
fn is_mouse_button_down() -> bool {
    false
}

fn is_cursor_in_overlay_outer_rect(overlay: &tauri::WebviewWindow, margin_px: f64) -> bool {
    let Ok(cursor) = overlay.cursor_position() else {
        return false;
    };
    let Ok(pos) = overlay.outer_position() else {
        return false;
    };
    let Ok(size) = overlay.outer_size() else {
        return false;
    };
    let left = pos.x as f64 - margin_px;
    let top = pos.y as f64 - margin_px;
    let right = pos.x as f64 + size.width as f64 + margin_px;
    let bottom = pos.y as f64 + size.height as f64 + margin_px;
    cursor.x >= left && cursor.x <= right && cursor.y >= top && cursor.y <= bottom
}

fn set_overlay_frame_active(app: &AppHandle, state: &AppState, active: bool) {
    let prev = state.overlay_frame_active.swap(active, Ordering::SeqCst);
    if prev != active {
        let _ = app.emit_to("overlay", "overlay-frame-active", active);
    }
}

fn activate_overlay_frame_monitor(app: &AppHandle, state: &Arc<AppState>, from_geometry: bool) {
    if state.overlay_locked.load(Ordering::SeqCst) {
        set_overlay_frame_active(app, state, false);
        return;
    }

    if from_geometry {
        state
            .overlay_last_geom_ms
            .store(now_epoch_ms(), Ordering::SeqCst);
    }

    let should_spawn = {
        let Ok(mut running) = state.overlay_frame_monitor.lock() else {
            return;
        };
        state.overlay_frame_gen.fetch_add(1, Ordering::SeqCst);
        set_overlay_frame_active(app, state, true);
        if *running {
            false
        } else {
            *running = true;
            true
        }
    };

    if !should_spawn {
        return;
    }

    let app_clone = app.clone();
    let state_clone = state.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let observed_gen = state_clone.overlay_frame_gen.load(Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(45)).await;

            let locked = state_clone.overlay_locked.load(Ordering::SeqCst);
            let active = state_clone.overlay_frame_active.load(Ordering::SeqCst);

            let (mouse_down, in_outer, recent_geom) = if locked || !active {
                (false, false, false)
            } else {
                let mouse = is_mouse_button_down();
                let inside = app_clone
                    .get_webview_window("overlay")
                    .map(|win| is_cursor_in_overlay_outer_rect(&win, 6.0))
                    .unwrap_or(false);
                let last_geom = state_clone.overlay_last_geom_ms.load(Ordering::SeqCst);
                let recent = now_epoch_ms().saturating_sub(last_geom) < 240;
                (mouse, inside, recent)
            };

            if !mouse_down && !in_outer && !recent_geom {
                let Ok(mut running) = state_clone.overlay_frame_monitor.lock() else {
                    break;
                };
                if !state_clone.overlay_locked.load(Ordering::SeqCst)
                    && state_clone.overlay_frame_active.load(Ordering::SeqCst)
                    && state_clone.overlay_frame_gen.load(Ordering::SeqCst) != observed_gen
                {
                    continue;
                }
                set_overlay_frame_active(&app_clone, &state_clone, false);
                *running = false;
                break;
            }
        }
    });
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

async fn apply_settings(app: &AppHandle, state: &AppState, new_settings: AppSettings) -> AppSettings {
    let sanitized = new_settings.sanitized();

    let prev_persist = {
        let mut guard = state.settings.write().await;
        let prev = guard.persist_to_registry;
        *guard = sanitized.clone();
        prev
    };

    state
        .overlay_locked
        .store(sanitized.locked, Ordering::SeqCst);
    if sanitized.locked {
        set_overlay_frame_active(app, state, false);
    }
    apply_overlay_window_settings(app, &sanitized);
    sync_tray_checks(state, &sanitized);
    let _ = app.emit("settings-updated", &sanitized);

    if sanitized.persist_to_registry {
        if let Err(err) = save_settings(&sanitized) {
            warn!("Failed to persist settings to registry: {err}");
        }
    } else if prev_persist {
        if let Err(err) = clear_settings() {
            warn!("Failed to clear registry settings: {err}");
        }
    }

    sanitized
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
    Ok(apply_settings(&app, &state, settings).await)
}

#[tauri::command]
async fn set_locked(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    locked: bool,
) -> Result<AppSettings, String> {
    let mut current = state.settings.read().await.clone();
    current.locked = locked;
    Ok(apply_settings(&app, &state, current).await)
}

#[tauri::command]
async fn check_overlay_frame_active(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<bool, String> {
    if state.overlay_locked.load(Ordering::SeqCst) {
        set_overlay_frame_active(&app, &state, false);
        return Ok(false);
    }
    let mouse_down = is_mouse_button_down();
    let in_outer = app
        .get_webview_window("overlay")
        .map(|win| is_cursor_in_overlay_outer_rect(&win, 6.0))
        .unwrap_or(false);
    let recent_geom =
        now_epoch_ms().saturating_sub(state.overlay_last_geom_ms.load(Ordering::SeqCst)) < 240;

    if mouse_down || in_outer || recent_geom {
        activate_overlay_frame_monitor(&app, state.inner(), false);
        Ok(true)
    } else {
        set_overlay_frame_active(&app, &state, false);
        Ok(false)
    }
}

#[tauri::command]
async fn clear_overlay_frame_active(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let recent_geom =
        now_epoch_ms().saturating_sub(state.overlay_last_geom_ms.load(Ordering::SeqCst)) < 240;
    if !is_mouse_button_down() && !recent_geom {
        set_overlay_frame_active(&app, &state, false);
    }
    Ok(())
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
    apply_settings(&app, &state, current).await;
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
        volume: Some(60),
        max_volume: Some(100),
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

fn advance_optimistic_position(pb: &mut PlaybackStateEvent, now_ms: u64) {
    if pb.is_playing && now_ms > pb.received_at_ms {
        let elapsed =
            ((now_ms - pb.received_at_ms) as f64 * pb.playback_speed as f64) as u64;
        pb.position_ms = if pb.duration_ms > 0 {
            (pb.position_ms + elapsed).min(pb.duration_ms)
        } else {
            pb.position_ms + elapsed
        };
        pb.received_at_ms = now_ms;
    }
}

#[tauri::command]
async fn control_playback(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    action: ControlAction,
    position_ms: Option<u64>,
    volume: Option<u32>,
) -> Result<(), String> {
    let connected = state.connection.read().await.connected_clients > 0;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let (clamped_pos, clamped_vol, effective_max_vol, prev_pos_ms) = {
        let playback_guard = state.playback.read().await;
        let prev_pos = playback_guard
            .as_ref()
            .map(|p| {
                let mut tmp = p.clone();
                advance_optimistic_position(&mut tmp, now_ms);
                tmp.position_ms
            })
            .unwrap_or(0);
        let pos_opt = match (action, position_ms) {
            (ControlAction::Seek | ControlAction::SeekAndPlay, Some(pos)) => {
                let dur = playback_guard.as_ref().map(|p| p.duration_ms).unwrap_or(0);
                Some(if dur > 0 { pos.min(dur) } else { pos })
            }
            _ => None,
        };
        let max_vol = playback_guard
            .as_ref()
            .and_then(|p| p.max_volume)
            .filter(|&m| m > 0)
            .unwrap_or(100);
        let vol_opt = match (action, volume) {
            (ControlAction::SetVolume, Some(vol)) => Some(vol.min(max_vol)),
            _ => None,
        };
        (pos_opt, vol_opt, max_vol, prev_pos)
    };

    if matches!(action, ControlAction::Seek | ControlAction::SeekAndPlay) {
        if let Some(pos) = clamped_pos {
            let track_key = state.current_track_key.read().await.clone();
            if !track_key.is_empty() {
                let mut guard_slot = state.pending_seek.write().await;
                let preserved_prev = guard_slot
                    .as_ref()
                    .filter(|g| g.track_key == track_key && Instant::now() < g.expires_at)
                    .map(|g| g.prev_ms)
                    .unwrap_or(prev_pos_ms);
                *guard_slot = Some(PendingSeekGuard {
                    track_key,
                    target_ms: pos,
                    prev_ms: preserved_prev,
                    expect_playing: matches!(action, ControlAction::SeekAndPlay),
                    expires_at: Instant::now() + Duration::from_millis(1200),
                });
            }
        }
    } else if matches!(action, ControlAction::Next | ControlAction::Previous) {
        *state.pending_seek.write().await = None;
    } else if matches!(action, ControlAction::SetVolume) {
        if let Some(vol) = clamped_vol {
            *state.pending_volume.write().await = Some(PendingVolumeGuard {
                target_volume: vol,
                max_volume: effective_max_vol,
                expires_at: Instant::now() + Duration::from_millis(900),
            });
        }
    }

    if connected {
        if let Some(outbound) = state.ws_outbound.read().await.as_ref() {
            let _ = outbound.send(ServerMessage::Control {
                action,
                position_ms: clamped_pos,
                volume: clamped_vol,
            });
        }
    }

    // Apply optimistic seek / seek_and_play / volume immediately (and local play/pause in offline demo mode)
    let updated_local = {
        let mut playback_guard = state.playback.write().await;
        if let Some(pb) = playback_guard.as_mut() {
            match action {
                ControlAction::Seek => {
                    if let Some(pos) = clamped_pos {
                        pb.position_ms = pos;
                        pb.received_at_ms = now_ms;
                        Some(pb.clone())
                    } else {
                        None
                    }
                }
                ControlAction::SeekAndPlay => {
                    if let Some(pos) = clamped_pos {
                        pb.position_ms = pos;
                        pb.is_playing = true;
                        pb.received_at_ms = now_ms;
                        Some(pb.clone())
                    } else {
                        None
                    }
                }
                ControlAction::SetVolume => {
                    if let Some(vol) = clamped_vol {
                        advance_optimistic_position(pb, now_ms);
                        pb.volume = Some(vol);
                        if pb.max_volume.unwrap_or(0) == 0 {
                            pb.max_volume = Some(100);
                        }
                        Some(pb.clone())
                    } else {
                        None
                    }
                }
                ControlAction::PlayPause | ControlAction::Play | ControlAction::Pause
                    if !connected =>
                {
                    advance_optimistic_position(pb, now_ms);
                    pb.is_playing = match action {
                        ControlAction::PlayPause => !pb.is_playing,
                        ControlAction::Play => true,
                        ControlAction::Pause => false,
                        _ => pb.is_playing,
                    };
                    pb.received_at_ms = now_ms;
                    Some(pb.clone())
                }
                _ => None,
            }
        } else {
            None
        }
    };

    if let Some(ev) = updated_local {
        let _ = app.emit("playback-updated", &ev);
    }

    Ok(())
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
                *state.pending_seek.write().await = None;
                *state.pending_volume.write().await = None;
                *state.current_track_key.write().await = String::new();
                *state.playback.write().await = None;
                let idle = LyricsPayload::idle();
                *state.lyrics.write().await = idle.clone();
                let _ = app.emit("playback-updated", Option::<PlaybackStateEvent>::None);
                let _ = app.emit("lyrics-updated", &idle);
            }
            TransportEvent::Playback(snapshot) => {
                let track_key = snapshot.track_key();
                let mut event_payload = PlaybackStateEvent::from(snapshot.clone());

                {
                    let mut guard_opt = state.pending_seek.write().await;
                    if let Some(guard) = guard_opt.as_ref() {
                        if Instant::now() >= guard.expires_at || guard.track_key != track_key {
                            *guard_opt = None;
                        } else {
                            let near_target =
                                event_payload.position_ms.abs_diff(guard.target_ms) <= 1500;
                            let near_prev =
                                event_payload.position_ms.abs_diff(guard.prev_ms) <= 1500;
                            if near_target {
                                if guard.expect_playing && !event_payload.is_playing {
                                    event_payload.is_playing = true;
                                } else {
                                    *guard_opt = None;
                                }
                            } else if near_prev {
                                event_payload.position_ms = guard.target_ms;
                                if guard.expect_playing {
                                    event_payload.is_playing = true;
                                }
                            } else {
                                *guard_opt = None;
                            }
                        }
                    }
                }

                {
                    let mut vol_guard_opt = state.pending_volume.write().await;
                    PendingVolumeGuard::reconcile(
                        &mut vol_guard_opt,
                        &mut event_payload.volume,
                        event_payload.max_volume,
                        Instant::now(),
                    );
                }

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
        .tooltip("FloatLyrics")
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
                        apply_settings(&app_clone, &state_clone, s).await;
                    });
                }
                "toggle_translation" => {
                    tauri::async_runtime::spawn(async move {
                        let mut s = state_clone.settings.read().await.clone();
                        s.show_translation = !s.show_translation;
                        apply_settings(&app_clone, &state_clone, s).await;
                    });
                }
                "toggle_track_info" => {
                    tauri::async_runtime::spawn(async move {
                        let mut s = state_clone.settings.read().await.clone();
                        s.show_track_info = !s.show_track_info;
                        apply_settings(&app_clone, &state_clone, s).await;
                    });
                }
                "toggle_overlay" => {
                    tauri::async_runtime::spawn(async move {
                        let mut s = state_clone.settings.read().await.clone();
                        s.overlay_visible = !s.overlay_visible;
                        apply_settings(&app_clone, &state_clone, s).await;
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
                        apply_settings(&app_clone, &state_clone, s).await;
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
            let initial_settings = load_settings();

            let (transport_tx, transport_rx) = mpsc::channel::<TransportEvent>(128);
            let (outbound_tx, _) = broadcast::channel::<ServerMessage>(128);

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
                playback: RwLock::new(None),
                lyrics: RwLock::new(LyricsPayload::idle()),
                connection: RwLock::new(initial_conn),
                active_clients: RwLock::new(HashSet::new()),
                lyrics_service: Arc::new(LyricsService::new()),
                transport_tx: transport_tx.clone(),
                ws_outbound: RwLock::new(Some(outbound_tx.clone())),
                pending_seek: RwLock::new(None),
                pending_volume: RwLock::new(None),
                current_track_key: RwLock::new(String::new()),
                fetch_generation: AtomicU64::new(0),
                tray_controls: Mutex::new(None),
                mdns_advertiser: Mutex::new(None),
                bt_server: Mutex::new(None),
                overlay_locked: AtomicBool::new(initial_settings.locked),
                overlay_frame_active: AtomicBool::new(false),
                overlay_last_geom_ms: AtomicU64::new(0),
                overlay_frame_gen: AtomicU64::new(0),
                overlay_frame_monitor: Mutex::new(false),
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
                let app_handle = window.app_handle().clone();
                let state = window.app_handle().state::<Arc<AppState>>().inner().clone();
                match event {
                    WindowEvent::Moved(pos) => {
                        if is_mouse_button_down() {
                            activate_overlay_frame_monitor(&app_handle, &state, true);
                        }
                        let x = pos.x;
                        let y = pos.y;
                        if x > -10_000 && y > -10_000 {
                            tauri::async_runtime::spawn(async move {
                                let mut s = state.settings.write().await;
                                s.window_x = Some(x);
                                s.window_y = Some(y);
                                if s.persist_to_registry {
                                    let _ = save_settings(&s);
                                }
                            });
                        }
                    }
                    WindowEvent::Resized(size) => {
                        if is_mouse_button_down() {
                            activate_overlay_frame_monitor(&app_handle, &state, true);
                        }
                        let w = size.width;
                        let h = size.height;
                        if w >= 320 && h >= 80 {
                            tauri::async_runtime::spawn(async move {
                                let mut s = state.settings.write().await;
                                s.window_width = Some(w);
                                s.window_height = Some(h);
                                if s.persist_to_registry {
                                    let _ = save_settings(&s);
                                }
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
            check_overlay_frame_active,
            clear_overlay_frame_active,
            open_settings_window,
            reset_overlay_position,
            simulate_playback,
            clear_playback,
            control_playback,
            get_connection_status,
            get_connect_qr,
            restart_bt_server
        ])
        .run(tauri::generate_context!())
        .expect("error while running FloatLyrics");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_volume_guard_suppresses_stale_snapshots_until_confirmed_or_expired() {
        let base = Instant::now();
        let mut slot = Some(PendingVolumeGuard {
            target_volume: 12,
            max_volume: 150,
            expires_at: base + Duration::from_millis(900),
        });

        // Stale snapshot from before set_volume arrives -> overridden to target_volume
        let mut stale_vol = Some(30);
        PendingVolumeGuard::reconcile(&mut slot, &mut stale_vol, Some(150), base + Duration::from_millis(80));
        assert_eq!(stale_vol, Some(12));
        assert!(slot.is_some());

        // Matching confirmation arrives -> guard clears immediately
        let mut confirmed_vol = Some(12);
        PendingVolumeGuard::reconcile(&mut slot, &mut confirmed_vol, Some(150), base + Duration::from_millis(120));
        assert_eq!(confirmed_vol, Some(12));
        assert!(slot.is_none());

        // Subsequent phone hardware volume change passes through unimpeded
        let mut phone_vol = Some(15);
        PendingVolumeGuard::reconcile(&mut slot, &mut phone_vol, Some(150), base + Duration::from_millis(160));
        assert_eq!(phone_vol, Some(15));
    }

    #[test]
    fn pending_volume_guard_clears_on_expiry_or_max_volume_change() {
        let base = Instant::now();
        let mut slot = Some(PendingVolumeGuard {
            target_volume: 140,
            max_volume: 150,
            expires_at: base + Duration::from_millis(900),
        });

        // After expiry (e.g. Safe Media Volume cap), real Android volume is accepted
        let mut capped_vol = Some(105);
        PendingVolumeGuard::reconcile(&mut slot, &mut capped_vol, Some(150), base + Duration::from_millis(950));
        assert_eq!(capped_vol, Some(105));
        assert!(slot.is_none());

        // Switching audio device with different max_volume clears guard immediately
        let mut slot2 = Some(PendingVolumeGuard {
            target_volume: 12,
            max_volume: 150,
            expires_at: base + Duration::from_millis(900),
        });
        let mut bt_vol = Some(6);
        PendingVolumeGuard::reconcile(&mut slot2, &mut bt_vol, Some(15), base + Duration::from_millis(50));
        assert_eq!(bt_vol, Some(6));
        assert!(slot2.is_none());
    }
}
