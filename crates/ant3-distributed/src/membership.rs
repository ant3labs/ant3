use crate::protocol::{DeviceId, Generation, WorkshopId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MemberState {
    Joining,
    Active,
    Draining,
    Offline,
    Revoked,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Member {
    pub device: DeviceId,
    pub display_name: String,
    pub state: MemberState,
    pub projects: Vec<String>,
    pub joined_generation: Generation,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Membership {
    pub workshop: WorkshopId,
    pub generation: Generation,
    pub members: Vec<Member>,
}

impl Membership {
    pub fn active_devices(&self) -> impl Iterator<Item = &str> {
        self.members.iter().filter_map(|member| {
            (member.state == MemberState::Active).then_some(member.device.as_str())
        })
    }

    pub fn has_active(&self, device: &str) -> bool {
        self.active_devices().any(|member| member == device)
    }

    pub fn active_count(&self) -> usize {
        self.active_devices().count()
    }
}
