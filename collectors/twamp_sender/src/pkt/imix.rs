// ---------------------------------------------------------------------
// IMix packet model
// ---------------------------------------------------------------------
// Copyright (C) 2021-2027, Gufo Labs
// See LICENSE for details
// ---------------------------------------------------------------------

use super::{NS, PacketSchedule, TrafficModel};
use common::AgentError;
use serde::Deserialize;
use std::convert::TryFrom;
use std::hash::Hash;

#[derive(Deserialize, Debug, Clone, Hash)]
pub struct Config {
    pub bandwidth: usize,
}

#[derive(Debug, Copy, Clone)]
pub struct ImixModel {
    next_ns: u64,
}

impl TryFrom<serde_yaml::Value> for ImixModel {
    type Error = AgentError;

    fn try_from(value: serde_yaml::Value) -> Result<Self, Self::Error> {
        let cfg = serde_yaml::from_value::<Config>(value)
            .map_err(|e| AgentError::ConfigurationError(e.to_string()))?;
        Ok(Self {
            next_ns: NS * IMIX_ROUND / (cfg.bandwidth * IMIX_SAMPLE_COUNT) as u64,
        })
    }
}

impl TrafficModel for ImixModel {
    fn schedule(&self) -> PacketSchedule {
        PacketSchedule::Table {
            next_ns: self.next_ns,
            table: IMIX_SAMPLE,
        }
    }
    fn max_size(&self) -> usize {
        IMIX1.max(IMIX2).max(IMIX3)
    }
}

/// IMIX iterator.
/// Simple IMIX model consists of 7 packets of 64 octets, 4 of 576 and one for 1500.
/// As TWAMP-Response is 20+8+41, pad small packets to 70 octets.  
const IMIX1: usize = 70;
const IMIX1_COUNT: usize = 7;
const IMIX2: usize = 576;
const IMIX2_COUNT: usize = 4;
const IMIX3: usize = 1500;
const IMIX3_COUNT: usize = 1;
const IMIX_SAMPLE_COUNT: usize = IMIX1_COUNT + IMIX2_COUNT + IMIX3_COUNT;
static IMIX_SAMPLE: &[usize; 12] = &[
    IMIX1, IMIX2, IMIX1, IMIX2, IMIX1, IMIX2, IMIX1, IMIX2, IMIX1, IMIX1, IMIX1, IMIX3,
];
const IMIX_ROUND: u64 =
    ((IMIX1_COUNT * IMIX1 + IMIX2_COUNT * IMIX2 + IMIX3_COUNT * IMIX3) * 8) as u64;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crate::pkt::{PacketModel, PacketSchedule};

    #[test]
    fn test_imix_model() {
        let yaml = r###"
        reflector: "127.0.0.1"
        n_packets: 100
        model: imix
        bandwidth: 12252000
        "###;
        let cfg = serde_yaml::from_str::<Config>(yaml).unwrap();
        let model = PacketModel::try_from(cfg).unwrap();
        // The schedule is the hot-path source of truth: it must agree with
        // `max_size`
        let sched = model.schedule();
        assert_eq!(
            sched,
            PacketSchedule::Table {
                next_ns: 233_648,
                table: IMIX_SAMPLE
            }
        );
        // The receive buffer is sized from `max_size()`: it must bound the
        // size of every packet in the sample round
        assert_eq!(model.max_size(), IMIX3);
        // Two full rounds: the table lookup wraps and stays bounded
        for seq in 0..2 * IMIX_SAMPLE_COUNT {
            assert!(model.max_size() >= sched.size(seq as u64));
        }
        for seq in 0..IMIX_SAMPLE_COUNT {
            assert_eq!(sched.size(seq as u64), IMIX_SAMPLE[seq % IMIX_SAMPLE_COUNT]);
        }
        assert_eq!(sched.next_ns(), 233_648);
    }
}
