// ---------------------------------------------------------------------
// Constant bitrate Packet Model
// ---------------------------------------------------------------------
// Copyright (C) 2021-2026, Gufo Labs
// See LICENSE for details
// ---------------------------------------------------------------------

use super::{GetPacket, NS, Packet};
use common::AgentError;
use serde::Deserialize;
use std::hash::Hash;

#[derive(Deserialize, Debug, Clone, Hash)]
pub struct Config {
    pub bandwidth: usize,
    pub size: usize,
}

#[derive(Debug, Copy, Clone)]
pub struct CbrModel {
    size: usize,
    next_ns: u64,
}

impl TryFrom<serde_yaml::Value> for CbrModel {
    type Error = AgentError;

    fn try_from(value: serde_yaml::Value) -> Result<Self, Self::Error> {
        let cfg = serde_yaml::from_value::<Config>(value)
            .map_err(|e| AgentError::ConfigurationError(e.to_string()))?;
        Ok(Self {
            size: cfg.size,
            next_ns: NS / (cfg.bandwidth / (cfg.size * 8)) as u64,
        })
    }
}

impl GetPacket for CbrModel {
    fn get_packet(&self, seq: u64) -> Packet {
        Packet {
            seq,
            size: self.size,
            next_ns: self.next_ns,
        }
    }
    fn max_size(&self) -> usize {
        self.size
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crate::pkt::{GetPacket, PacketModel};

    #[test]
    fn test_cbr_model() {
        let yaml = r###"
        reflector: "127.0.0.1"
        n_packets: 100
        model: cbr
        bandwidth: 8000000
        size: 100
        "###;
        let cfg = serde_yaml::from_str::<Config>(yaml).unwrap();
        let model = PacketModel::try_from(cfg).unwrap();
        let pkt = model.get_packet(0);
        let expected = Packet {
            seq: 0,
            size: 100,
            next_ns: 100_000,
        };
        assert_eq!(pkt, expected);
        // The receive buffer is sized from `max_size()`: it must match the
        // configured packet size
        assert_eq!(model.max_size(), 100);
    }
}
