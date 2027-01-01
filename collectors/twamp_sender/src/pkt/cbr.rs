// ---------------------------------------------------------------------
// Constant bitrate Packet Model
// ---------------------------------------------------------------------
// Copyright (C) 2021-2027, Gufo Labs
// See LICENSE for details
// ---------------------------------------------------------------------

use super::{NS, PacketSchedule, TrafficModel};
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

impl TrafficModel for CbrModel {
    fn schedule(&self) -> PacketSchedule {
        PacketSchedule::Uniform {
            next_ns: self.next_ns,
            size: self.size,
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
    use crate::pkt::{PacketModel, PacketSchedule};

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
        // The schedule is the hot-path source of truth: it must agree with
        // `max_size`
        let sched = model.schedule();
        assert_eq!(
            sched,
            PacketSchedule::Uniform {
                next_ns: 100_000,
                size: 100
            }
        );
        for seq in 0..4u64 {
            assert_eq!(sched.size(seq), 100);
        }
        assert_eq!(sched.next_ns(), 100_000);
        // The receive buffer is sized from `max_size()`: it must match the
        // configured packet size
        assert_eq!(model.max_size(), 100);
    }
}
