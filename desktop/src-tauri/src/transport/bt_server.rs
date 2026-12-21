use crate::protocol::{ClientMessage, ServerMessage};
use crate::transport::TransportEvent;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
use tracing::{debug, info, warn};
use windows::core::{Ref, GUID};
use windows::Devices::Bluetooth::BluetoothAdapter;
use windows::Devices::Bluetooth::Rfcomm::{RfcommServiceId, RfcommServiceProvider};
use windows::Devices::Radios::RadioState;
use windows::Foundation::TypedEventHandler;
use windows::Networking::Sockets::{
    StreamSocket, StreamSocketListener, StreamSocketListenerConnectionReceivedEventArgs,
};
use windows::Storage::Streams::{DataReader, DataWriter, InputStreamOptions};

pub const BT_SERVICE_UUID_STR: &str = "8f3c7a10-4b2e-4f91-9a6d-2e5c1b8a7d01";
const BT_SERVICE_UUID_U128: u128 = 0x8f3c7a10_4b2e_4f91_9a6d_2e5c1b8a7d01;

// Separate ID space from WS client IDs so active_clients never collide.
static NEXT_BT_CLIENT_ID: AtomicU64 = AtomicU64::new(1_000_000);

pub enum BtSupervisorCmd {
    Restart,
    Shutdown,
}

pub struct BtServerHandle {
    stop_flag: Arc<AtomicBool>,
    cmd_tx: std::sync::mpsc::Sender<BtSupervisorCmd>,
}

impl BtServerHandle {
    pub fn restart(&self) {
        let _ = self.cmd_tx.send(BtSupervisorCmd::Restart);
    }
}

impl Drop for BtServerHandle {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = self.cmd_tx.send(BtSupervisorCmd::Shutdown);
    }
}

pub fn extract_ndjson_lines(buffer: &mut Vec<u8>) -> Vec<String> {
    let mut lines = Vec::new();
    while let Some(pos) = buffer.iter().position(|&b| b == b'\n') {
        let raw_line: Vec<u8> = buffer.drain(..=pos).collect();
        let line_slice = &raw_line[..raw_line.len().saturating_sub(1)];
        let text = String::from_utf8_lossy(line_slice).trim().to_string();
        if !text.is_empty() {
            lines.push(text);
        }
    }
    lines
}

struct ActiveBtEndpoint {
    provider: RfcommServiceProvider,
    listener: StreamSocketListener,
}

impl ActiveBtEndpoint {
    fn teardown(self) {
        let _ = self.provider.StopAdvertising();
        let _ = self.listener.Close();
    }
}

fn check_bluetooth_radio_on() -> Result<bool, String> {
    let adapter = BluetoothAdapter::GetDefaultAsync()
        .map_err(|e| format!("无法获取默认蓝牙适配器: {e}"))?
        .join()
        .map_err(|e| format!("未检测到系统蓝牙适配器: {e}"))?;

    let radio = adapter
        .GetRadioAsync()
        .map_err(|e| format!("无法查询蓝牙开关状态: {e}"))?
        .join()
        .map_err(|e| format!("蓝牙开关查询失败: {e}"))?;

    let state = radio
        .State()
        .map_err(|e| format!("读取蓝牙状态失败: {e}"))?;

    Ok(state == RadioState::On)
}

fn create_active_endpoint(
    event_tx: &mpsc::Sender<TransportEvent>,
    outbound_tx: &broadcast::Sender<ServerMessage>,
    stop_flag: &Arc<AtomicBool>,
) -> Result<ActiveBtEndpoint, String> {
    let guid = GUID::from_u128(BT_SERVICE_UUID_U128);
    let service_id = RfcommServiceId::FromUuid(guid)
        .map_err(|e| format!("RfcommServiceId::FromUuid failed: {e}"))?;

    let provider = RfcommServiceProvider::CreateAsync(&service_id)
        .map_err(|e| format!("蓝牙适配器不可用或未开启: {e}"))?
        .join()
        .map_err(|e| format!("创建蓝牙 RFCOMM 服务失败 (请检查系统蓝牙是否开启): {e}"))?;

    let listener = StreamSocketListener::new()
        .map_err(|e| format!("StreamSocketListener::new failed: {e}"))?;

    let event_tx_cb = event_tx.clone();
    let outbound_tx_cb = outbound_tx.clone();
    let stop_flag_cb = stop_flag.clone();

    let handler = TypedEventHandler::<
        StreamSocketListener,
        StreamSocketListenerConnectionReceivedEventArgs,
    >::new(move |_sender, args: Ref<StreamSocketListenerConnectionReceivedEventArgs>| {
        if stop_flag_cb.load(Ordering::SeqCst) {
            return Ok(());
        }
        if let Some(args) = args.as_ref() {
            if let Ok(socket) = args.Socket() {
                let tx = event_tx_cb.clone();
                let out = outbound_tx_cb.clone();
                let stop = stop_flag_cb.clone();
                std::thread::Builder::new()
                    .name("bt-rfcomm-client".to_string())
                    .spawn(move || handle_bt_client(socket, tx, out, stop))
                    .ok();
            }
        }
        Ok(())
    });

    listener
        .ConnectionReceived(&handler)
        .map_err(|e| format!("ConnectionReceived registration failed: {e}"))?;

    let service_name = provider
        .ServiceId()
        .and_then(|id| id.AsString())
        .map_err(|e| format!("provider ServiceId failed: {e}"))?;

    listener
        .BindServiceNameAsync(&service_name)
        .map_err(|e| format!("BindServiceNameAsync failed: {e}"))?
        .join()
        .map_err(|e| format!("BindServiceNameAsync await failed: {e}"))?;

    if let Err(err) = provider.StartAdvertisingWithRadioDiscoverability(&listener, true) {
        warn!("StartAdvertisingWithRadioDiscoverability failed ({err}), retrying StartAdvertising");
        provider
            .StartAdvertising(&listener)
            .map_err(|e| format!("StartAdvertising failed: {e}"))?;
    }

    info!("Bluetooth RFCOMM server advertising UUID {BT_SERVICE_UUID_STR}");
    Ok(ActiveBtEndpoint { provider, listener })
}

pub fn spawn_bt_supervisor<F>(
    event_tx: mpsc::Sender<TransportEvent>,
    outbound_tx: broadcast::Sender<ServerMessage>,
    on_status: F,
) -> Result<BtServerHandle, String>
where
    F: Fn(bool, Option<String>) + Send + 'static,
{
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_flag_thread = stop_flag.clone();
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<BtSupervisorCmd>();

    std::thread::Builder::new()
        .name("bt-rfcomm-supervisor".to_string())
        .spawn(move || {
            let mut active: Option<ActiveBtEndpoint> = None;
            let mut last_reported: Option<(bool, Option<String>)> = None;

            let mut report = |running: bool, err: Option<String>| {
                let next = (running, err);
                if last_reported.as_ref() != Some(&next) {
                    last_reported = Some(next.clone());
                    on_status(next.0, next.1);
                }
            };

            loop {
                if stop_flag_thread.load(Ordering::SeqCst) {
                    break;
                }

                let mut force_restart = false;
                while let Ok(cmd) = cmd_rx.try_recv() {
                    match cmd {
                        BtSupervisorCmd::Restart => force_restart = true,
                        BtSupervisorCmd::Shutdown => {
                            stop_flag_thread.store(true, Ordering::SeqCst);
                        }
                    }
                }
                if stop_flag_thread.load(Ordering::SeqCst) {
                    break;
                }

                if force_restart {
                    if let Some(ep) = active.take() {
                        ep.teardown();
                    }
                }

                match check_bluetooth_radio_on() {
                    Ok(true) => {
                        if active.is_none() {
                            match create_active_endpoint(&event_tx, &outbound_tx, &stop_flag_thread)
                            {
                                Ok(ep) => {
                                    active = Some(ep);
                                    report(true, None);
                                }
                                Err(err) => {
                                    warn!("Bluetooth RFCOMM init error: {err}");
                                    report(false, Some(err));
                                }
                            }
                        }
                    }
                    Ok(false) => {
                        if let Some(ep) = active.take() {
                            info!("Bluetooth radio turned off; stopping RFCOMM listener");
                            ep.teardown();
                        }
                        report(false, Some("系统蓝牙已关闭，开启后将自动恢复".to_string()));
                    }
                    Err(err) => {
                        if let Some(ep) = active.take() {
                            ep.teardown();
                        }
                        report(false, Some(err));
                    }
                }

                match cmd_rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(BtSupervisorCmd::Restart) => {
                        if let Some(ep) = active.take() {
                            ep.teardown();
                        }
                    }
                    Ok(BtSupervisorCmd::Shutdown) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
            }

            if let Some(ep) = active.take() {
                ep.teardown();
            }
        })
        .map_err(|e| format!("failed to spawn Bluetooth supervisor thread: {e}"))?;

    Ok(BtServerHandle { stop_flag, cmd_tx })
}

fn handle_bt_client(
    socket: StreamSocket,
    event_tx: mpsc::Sender<TransportEvent>,
    outbound_tx: broadcast::Sender<ServerMessage>,
    stop_flag: Arc<AtomicBool>,
) {
    let client_id = NEXT_BT_CLIENT_ID.fetch_add(1, Ordering::Relaxed);
    info!("Bluetooth RFCOMM client #{client_id} connected");
    let _ = event_tx.blocking_send(TransportEvent::ClientConnected { client_id });

    let (direct_tx, direct_rx) = std::sync::mpsc::channel::<ServerMessage>();
    let client_alive = Arc::new(AtomicBool::new(true));
    let client_alive_writer = client_alive.clone();
    let stop_writer = stop_flag.clone();

    let writer_handle = socket.OutputStream().ok().and_then(|out_stream| {
        DataWriter::CreateDataWriter(&out_stream).ok().map(|writer| {
            let mut broadcast_rx = outbound_tx.subscribe();
            std::thread::Builder::new()
                .name(format!("bt-writer-{client_id}"))
                .spawn(move || {
                    while client_alive_writer.load(Ordering::SeqCst)
                        && !stop_writer.load(Ordering::SeqCst)
                    {
                        let mut sent_any = false;
                        while let Ok(msg) = direct_rx.try_recv() {
                            sent_any = true;
                            if !write_ndjson_msg(&writer, &msg) {
                                return;
                            }
                        }
                        loop {
                            match broadcast_rx.try_recv() {
                                Ok(msg) => {
                                    sent_any = true;
                                    if !write_ndjson_msg(&writer, &msg) {
                                        return;
                                    }
                                }
                                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                                Err(broadcast::error::TryRecvError::Closed) => return,
                                Err(broadcast::error::TryRecvError::Empty) => break,
                            }
                        }
                        if !sent_any {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                    }
                })
                .ok()
        })
    });

    if let Ok(input_stream) = socket.InputStream() {
        if let Ok(reader) = DataReader::CreateDataReader(&input_stream) {
            let _ = reader.SetInputStreamOptions(InputStreamOptions::Partial);
            let mut line_buf: Vec<u8> = Vec::with_capacity(2048);

            while !stop_flag.load(Ordering::SeqCst) {
                let loaded = match reader.LoadAsync(4096) {
                    Ok(op) => match op.join() {
                        Ok(n) => n,
                        Err(_) => break,
                    },
                    Err(_) => break,
                };
                if loaded == 0 {
                    break;
                }

                let avail = reader.UnconsumedBufferLength().unwrap_or(0) as usize;
                if avail == 0 {
                    continue;
                }
                let mut chunk = vec![0u8; avail];
                if reader.ReadBytes(&mut chunk).is_err() {
                    break;
                }
                line_buf.extend_from_slice(&chunk);

                for line in extract_ndjson_lines(&mut line_buf) {
                    match serde_json::from_str::<ClientMessage>(&line) {
                        Ok(ClientMessage::Hello {
                            protocol_version,
                            device_name,
                            app_version,
                        }) => {
                            info!(
                                "BT Client #{client_id} hello: device={device_name} v{app_version} proto={protocol_version}"
                            );
                            if !device_name.trim().is_empty() {
                                let _ = event_tx.blocking_send(TransportEvent::ClientIdentified {
                                    device_name: format!("{} (蓝牙)", device_name.trim()),
                                });
                            }
                        }
                        Ok(ClientMessage::Playback(snapshot)) => {
                            debug!(
                                "BT Playback from #{client_id}: {} - {} ({}ms)",
                                snapshot.title, snapshot.artist, snapshot.position_ms
                            );
                            let _ = event_tx.blocking_send(TransportEvent::Playback(snapshot));
                        }
                        Ok(ClientMessage::Cleared) => {
                            let _ = event_tx.blocking_send(TransportEvent::Cleared);
                        }
                        Ok(ClientMessage::Ping { ts }) => {
                            let _ = direct_tx.send(ServerMessage::Pong { ts });
                        }
                        Err(err) => {
                            debug!("Ignored malformed BT message from #{client_id}: {err}");
                        }
                    }
                }
            }
        }
    }

    client_alive.store(false, Ordering::SeqCst);
    let _ = socket.Close();
    if let Some(Some(handle)) = writer_handle {
        let _ = handle.join();
    }
    info!("Bluetooth RFCOMM client #{client_id} disconnected");
    let _ = event_tx.blocking_send(TransportEvent::ClientDisconnected { client_id });
}

fn write_ndjson_msg(writer: &DataWriter, msg: &ServerMessage) -> bool {
    let Ok(mut json) = serde_json::to_string(msg) else {
        return true;
    };
    json.push('\n');
    if writer.WriteBytes(json.as_bytes()).is_err() {
        return false;
    }
    match writer.StoreAsync() {
        Ok(op) => op.join().is_ok(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_complete_ndjson_lines_and_keeps_remainder() {
        let mut buf = b"{\"type\":\"cleared\"}\n\n{\"type\":\"ping\",\"ts\":12".to_vec();
        let lines = extract_ndjson_lines(&mut buf);
        assert_eq!(lines, vec![r#"{"type":"cleared"}"#]);
        assert_eq!(buf, br#"{"type":"ping","ts":12"#);

        buf.extend_from_slice(b"3}\r\n");
        let lines2 = extract_ndjson_lines(&mut buf);
        assert_eq!(lines2, vec![r#"{"type":"ping","ts":123}"#]);
        assert!(buf.is_empty());
    }
}
