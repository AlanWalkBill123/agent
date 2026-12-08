//! Enhanced fork: the default Linux build's stand-in for `mod.rs`. It collects
//! nothing, announces nothing and never wakes, so this build behaves exactly as
//! upstream's. The custom Linux edition (`--features custom-linux`) and the
//! Windows agent compile `mod.rs` instead.

use std::net::SocketAddr;

use tokio_tungstenite::tungstenite::Message;

pub struct Exposure;

impl Exposure {
    pub fn new(_enabled: bool) -> Self {
        Exposure
    }

    pub fn extend_hello(&self, _hello: &mut serde_json::Value) {}

    pub fn start_session(&mut self) {}

    pub fn hub_reads(&mut self, _yes: bool) {}

    pub async fn wait(&self) {
        std::future::pending().await
    }

    pub fn tick(&mut self, _local: Option<SocketAddr>) -> Option<Message> {
        None
    }

    pub fn resync(&mut self) -> Option<Message> {
        None
    }
}
