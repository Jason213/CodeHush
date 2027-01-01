//! 真实网络上的拨号：局域网直连，或经中继。浏览器里没有这两种，网页版由应用自己提供拨号。

use ch_channel::{
    Carrier, CarrierError, DeviceId, Heard, RelayCarrier, RelayConnection, TcpCarrier,
};

use crate::session::{Dialer, LAN_LIMIT, Route};
use crate::store::SavedMac;

/// 真实网络上的拨号：局域网直连，或经中继(每次拨号新建一条中继连接)。
pub struct NetDialer;

/// 真实网络上的承载。
pub enum NetCarrier {
    /// 局域网直连。
    Lan(TcpCarrier),
    /// 经中继；同时持有它所在的中继连接，连接被丢弃时会关闭，所以要一起活着。
    Relay(RelayCarrier, RelayConnection),
}

impl Carrier for NetCarrier {
    async fn send(&mut self, frame: Vec<u8>) -> Result<(), CarrierError> {
        match self {
            Self::Lan(carrier) => carrier.send(frame).await,
            Self::Relay(carrier, _) => carrier.send(frame).await,
        }
    }

    async fn recv(&mut self) -> Result<Vec<u8>, CarrierError> {
        match self {
            Self::Lan(carrier) => carrier.recv().await,
            Self::Relay(carrier, _) => carrier.recv().await,
        }
    }

    fn report_to(&mut self, heard: Heard) {
        match self {
            Self::Lan(carrier) => carrier.report_to(heard),
            Self::Relay(carrier, _) => carrier.report_to(heard),
        }
    }
}

impl Dialer for NetDialer {
    type Carrier = NetCarrier;

    async fn dial(
        &self,
        mac: &SavedMac,
        me: DeviceId,
        route: &Route,
    ) -> Result<NetCarrier, CarrierError> {
        match route {
            Route::Lan(address) => Ok(NetCarrier::Lan(
                TcpCarrier::connect(address, LAN_LIMIT).await?,
            )),
            Route::Relay => {
                let relay = mac
                    .relay
                    .as_deref()
                    .ok_or_else(|| CarrierError::Other("没有配置中继".to_owned()))?;
                let connection = RelayConnection::connect(relay, &mac.access_code, me).await?;
                Ok(NetCarrier::Relay(
                    connection.carrier_to(mac.mac_id),
                    connection,
                ))
            }
        }
    }
}
