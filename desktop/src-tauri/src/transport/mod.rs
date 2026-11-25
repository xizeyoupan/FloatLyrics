pub mod bt_server;
pub mod discovery;
pub mod ws_server;

use crate::protocol::PlaybackSnapshot;

#[derive(Debug, Clone)]
pub enum TransportEvent {
    ClientConnected {
        client_id: u64,
    },
    ClientIdentified {
        device_name: String,
    },
    ClientDisconnected {
        client_id: u64,
    },
    Playback(PlaybackSnapshot),
    Cleared,
}
