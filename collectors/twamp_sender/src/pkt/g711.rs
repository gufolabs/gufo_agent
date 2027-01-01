// ---------------------------------------------------------------------
// G.711 Packet model
// ---------------------------------------------------------------------
// Copyright (C) 2021-2026 The NOC Project
// See LICENSE for details
// ---------------------------------------------------------------------

use super::{GetPacket, NS, Packet};
use common::AgentError;
use emodel::{CodecEModel, G711_CODEC_EMODEL};
use serde::Deserialize;
use std::convert::TryFrom;
use std::hash::Hash;

#[derive(Deserialize, Debug, Clone, Hash)]
pub struct Config {}

#[derive(Debug, Copy, Clone)]
pub struct G711Model;

impl TryFrom<serde_yaml::Value> for G711Model {
    type Error = AgentError;

    fn try_from(value: serde_yaml::Value) -> Result<Self, Self::Error> {
        let _cfg = serde_yaml::from_value::<Config>(value)
            .map_err(|e| AgentError::ConfigurationError(e.to_string()))?;
        Ok(Self)
    }
}

// IPv4 header (20) + UDP (8) + TWAMP header (12) + 160 octets of payload
const SIZE: usize = 20 + 8 + 12 + 160;

impl GetPacket for G711Model {
    fn get_packet(&self, seq: u64) -> Packet {
        Packet {
            seq,
            size: SIZE,
            next_ns: NS / 50,
        }
    }
    fn max_size(&self) -> usize {
        SIZE
    }
    fn get_emodel(&self) -> Option<&'static CodecEModel> {
        Some(&G711_CODEC_EMODEL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crate::pkt::{GetPacket, PacketModel};

    #[test]
    fn test_g711_model() {
        let yaml = r###"
        reflector: "127.0.0.1"
        n_packets: 100
        model: g711
        "###;
        let cfg = serde_yaml::from_str::<Config>(yaml).unwrap();
        let model = PacketModel::try_from(cfg).unwrap();
        let pkt = model.get_packet(0);
        let expected = Packet {
            seq: 0,
            size: 200,
            next_ns: 20_000_000,
        };
        assert_eq!(pkt, expected);
        // The receive buffer is sized from `max_size()`: it must match the
        // actual packet size
        assert_eq!(model.max_size(), SIZE);
    }
}
