// --------------------------------------------------------------------
// Gufo Agent: Packet Models
// --------------------------------------------------------------------
// Copyright (C) 2021-2027, Gufo Labs
// --------------------------------------------------------------------

mod cbr;
mod g711;
mod g729;
mod imix;
use super::Config;
use cbr::CbrModel;
use common::AgentError;
use emodel::CodecEModel;
use enum_dispatch::enum_dispatch;
use g711::G711Model;
use g729::G729Model;
use imix::ImixModel;

/// Precomputed packet-size and pacing schedule for the hot send loop. The
/// schedule is built once per session (a single dispatch instead of one per
/// packet) and the loop then uses direct monomorphized accessors: a constant
/// for fixed-size models, a repeating-table lookup for imix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketSchedule {
    /// Fixed packet size and fixed inter-packet interval (g711, g729, cbr)
    Uniform {
        /// Inter-packet interval in nanoseconds (0 = flood mode)
        next_ns: u64,
        /// Packet size in octets
        size: usize,
    },
    /// Repeating table of packet sizes and a fixed inter-packet interval
    /// (imix): packet `seq` uses `table[seq % table.len()]`
    Table {
        /// Inter-packet interval in nanoseconds (0 = flood mode)
        next_ns: u64,
        /// One round of the size table
        table: &'static [usize],
    },
}

impl PacketSchedule {
    /// The size (octets) of the packet at `seq`
    pub fn size(&self, seq: u64) -> usize {
        match self {
            Self::Uniform { size, .. } => *size,
            Self::Table { table, .. } => table[seq as usize % table.len()],
        }
    }
    /// The inter-packet interval in nanoseconds (0 = flood mode)
    pub fn next_ns(&self) -> u64 {
        match self {
            Self::Uniform { next_ns, .. } => *next_ns,
            Self::Table { next_ns, .. } => *next_ns,
        }
    }
}

// Nanosecond
pub(crate) const NS: u64 = 1_000_000_000;

#[derive(Clone)]
#[enum_dispatch(TrafficModel)]
pub enum PacketModel {
    G711(G711Model),
    G729(G729Model),
    Cbr(CbrModel),
    Imix(ImixModel),
}

#[enum_dispatch]
pub trait TrafficModel {
    /// Precompute the packet-size and pacing schedule of the hot send loop
    fn schedule(&self) -> PacketSchedule;
    /// The largest frame (octets) this model produces, before network overhead
    fn max_size(&self) -> usize;
    fn get_emodel(&self) -> Option<&'static CodecEModel> {
        None
    }
}

impl TryFrom<Config> for PacketModel {
    type Error = AgentError;

    fn try_from(value: Config) -> Result<Self, Self::Error> {
        match value.model.as_str() {
            "g711" => Ok(PacketModel::G711(G711Model::try_from(value.model_config)?)),
            "g729" => Ok(PacketModel::G729(G729Model::try_from(value.model_config)?)),
            "cbr" => Ok(PacketModel::Cbr(CbrModel::try_from(value.model_config)?)),
            "imix" => Ok(PacketModel::Imix(ImixModel::try_from(value.model_config)?)),
            _ => Err(AgentError::ConfigurationError(format!(
                "Invalid model: {}",
                value.model
            ))),
        }
    }
}
