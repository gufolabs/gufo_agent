// ---------------------------------------------------------------------
// G.711 Packet model
// ---------------------------------------------------------------------
// Copyright (C) 2021-2027 The NOC Project
// See LICENSE for details
// ---------------------------------------------------------------------

use super::{NS, PacketSchedule, TrafficModel};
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

impl TrafficModel for G711Model {
    fn schedule(&self) -> PacketSchedule {
        PacketSchedule::Uniform {
            next_ns: NS / 50,
            size: SIZE,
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
    use crate::pkt::{PacketModel, PacketSchedule};

    #[test]
    fn test_g711_model() {
        let yaml = r###"
        reflector: "127.0.0.1"
        n_packets: 100
        model: g711
        "###;
        let cfg = serde_yaml::from_str::<Config>(yaml).unwrap();
        let model = PacketModel::try_from(cfg).unwrap();
        // The schedule is the hot-path source of truth: it must agree with
        // `max_size`
        let sched = model.schedule();
        assert_eq!(
            sched,
            PacketSchedule::Uniform {
                next_ns: 20_000_000,
                size: SIZE
            }
        );
        for seq in 0..4u64 {
            assert_eq!(sched.size(seq), SIZE);
        }
        assert_eq!(sched.next_ns(), 20_000_000);
        // The receive buffer is sized from `max_size()`: it must match the
        // actual packet size
        assert_eq!(model.max_size(), SIZE);
    }
}
