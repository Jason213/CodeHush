//! 身份、配对、Noise 握手与端到端加密的信息通道。
//!
//! 同一套握手和帧格式可以跑在任何按帧收发的承载上：内存、中继、局域网。

mod b64;
mod carrier;
mod identity;
mod pairing;
#[cfg(not(target_arch = "wasm32"))]
mod relay;
pub mod rt;
mod secure;
#[cfg(not(target_arch = "wasm32"))]
mod tcp;
#[cfg(not(target_arch = "wasm32"))]
mod ws;

pub use carrier::{Carrier, CarrierError, Heard, MemoryCarrier, memory_pair};
pub use identity::{DeviceId, Identity};
pub use pairing::{PairingError, PairingPayload, PairingTokenBook, TOKEN_TTL, relay_url_allowed};
#[cfg(not(target_arch = "wasm32"))]
pub use relay::{RelayCarrier, RelayConnection};
pub use secure::{
    Auth, AuthDecision, ChannelError, ChannelReceiver, ChannelSender, MAX_MESSAGE_BYTES, PeerHello,
    SecureChannel,
};
#[cfg(not(target_arch = "wasm32"))]
pub use tcp::TcpCarrier;
#[cfg(not(target_arch = "wasm32"))]
pub use ws::WsCarrier;
