use crate::protocol::{ClientMessage, ServerMessage};
use crate::transport::TransportEvent;
use futures_util::{SinkExt, StreamExt};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

static NEXT_CLIENT_ID: AtomicU64 = AtomicU64::new(1);

pub async fn start_ws_server(
    port: u16,
    event_tx: mpsc::Sender<TransportEvent>,
    outbound_tx: broadcast::Sender<ServerMessage>,
) -> Result<(), String> {
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Failed to bind WebSocket server on {addr}: {e}"))?;

    let outbound_tx_clone = outbound_tx;

    info!("WebSocket server listening on ws://0.0.0.0:{port}/ws");

    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, peer_addr)) => {
                    let tx = event_tx.clone();
                    let outbound = outbound_tx_clone.clone();
                    tokio::spawn(handle_connection(stream, peer_addr, tx, outbound));
                }
                Err(err) => {
                    warn!("WebSocket accept error: {err}");
                }
            }
        }
    });

    Ok(())
}

async fn handle_connection(
    stream: TcpStream,
    peer_addr: SocketAddr,
    event_tx: mpsc::Sender<TransportEvent>,
    outbound_tx: broadcast::Sender<ServerMessage>,
) {
    let ws_stream = match accept_async(stream).await {
        Ok(ws) => ws,
        Err(err) => {
            warn!("WebSocket handshake failed from {peer_addr}: {err}");
            return;
        }
    };

    let client_id = NEXT_CLIENT_ID.fetch_add(1, Ordering::Relaxed);
    info!("Android/WS client #{client_id} connected from {peer_addr}");
    let _ = event_tx
        .send(TransportEvent::ClientConnected { client_id })
        .await;

    let (mut ws_write, mut ws_read) = ws_stream.split();
    let (direct_tx, mut direct_rx) = mpsc::channel::<ServerMessage>(32);
    let mut broadcast_rx = outbound_tx.subscribe();

    let writer_handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(msg) = direct_rx.recv() => {
                    if let Ok(json) = serde_json::to_string(&msg) {
                        if ws_write.send(Message::Text(json.into())).await.is_err() {
                            break;
                        }
                    }
                }
                res = broadcast_rx.recv() => {
                    match res {
                        Ok(msg) => {
                            if let Ok(json) = serde_json::to_string(&msg) {
                                if ws_write.send(Message::Text(json.into())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                else => break,
            }
        }
    });

    while let Some(frame) = ws_read.next().await {
        match frame {
            Ok(Message::Text(text)) => match serde_json::from_str::<ClientMessage>(&text) {
                Ok(ClientMessage::Hello {
                    protocol_version,
                    device_name,
                    app_version,
                }) => {
                    info!(
                        "Client #{client_id} hello: device={device_name} v{app_version} proto={protocol_version}"
                    );
                    if !device_name.trim().is_empty() {
                        let _ = event_tx
                            .send(TransportEvent::ClientIdentified {
                                device_name: device_name.trim().to_string(),
                            })
                            .await;
                    }
                }
                Ok(ClientMessage::Playback(snapshot)) => {
                    debug!(
                        "Playback from #{client_id}: {} - {} ({}ms)",
                        snapshot.title, snapshot.artist, snapshot.position_ms
                    );
                    let _ = event_tx.send(TransportEvent::Playback(snapshot)).await;
                }
                Ok(ClientMessage::Cleared) => {
                    let _ = event_tx.send(TransportEvent::Cleared).await;
                }
                Ok(ClientMessage::Ping { ts }) => {
                    let _ = direct_tx.send(ServerMessage::Pong { ts }).await;
                }
                Err(err) => {
                    debug!("Ignored malformed WS message from #{client_id}: {err}");
                }
            },
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(err) => {
                debug!("WS read error from #{client_id}: {err}");
                break;
            }
        }
    }

    writer_handle.abort();
    info!("Client #{client_id} disconnected");
    let _ = event_tx
        .send(TransportEvent::ClientDisconnected { client_id })
        .await;
}
