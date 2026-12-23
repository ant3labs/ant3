use serde::{Deserialize, Serialize};

pub type WorkshopId = String;
pub type DeviceId = String;
pub type RunId = String;
pub type TaskId = String;
pub type ArtifactId = String;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProtocolVersion {
    pub major: u16,
    pub minor: u16,
}

impl ProtocolVersion {
    pub const CURRENT: Self = Self { major: 1, minor: 0 };

    pub fn compatible_with(&self, other: &Self) -> bool {
        self.major == other.major && self.minor <= other.minor
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Generation {
    pub value: u64,
    pub issued_by: DeviceId,
}

impl Generation {
    pub fn is_newer_than(&self, previous: &Self) -> bool {
        self.value > previous.value
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum DistributedEvent {
    MembershipChanged {
        generation: Generation,
    },
    DispatchReserved {
        task: TaskId,
        run: RunId,
    },
    MirrorAdvanced {
        device: DeviceId,
        sequence: u64,
    },
    ChunkCommitted {
        artifact: ArtifactId,
        offset: u64,
        size: u64,
    },
    DeliveryCommitted {
        artifact: ArtifactId,
        device: DeviceId,
    },
    HandoffAccepted {
        run: RunId,
        from: DeviceId,
        to: DeviceId,
    },
}
