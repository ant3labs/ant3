use crate::protocol::{DeviceId, Generation, ProtocolVersion, WorkshopId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceEndpoint {
    pub device: DeviceId,
    pub endpoint: String,
    pub protocol: ProtocolVersion,
    pub generation: Generation,
}

impl DeviceEndpoint {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.device.trim().is_empty() {
            return Err("device_id_required");
        }
        if self.endpoint.trim().is_empty() {
            return Err("endpoint_required");
        }
        if !self.protocol.compatible_with(&ProtocolVersion::CURRENT) {
            return Err("protocol_incompatible");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Topology {
    pub workshop: WorkshopId,
    pub generation: Generation,
    pub members: Vec<DeviceEndpoint>,
}

impl Topology {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.workshop.trim().is_empty() {
            return Err("workshop_id_required");
        }
        let mut ids = HashSet::new();
        for member in &self.members {
            member.validate()?;
            if !ids.insert(&member.device) {
                return Err("duplicate_device");
            }
        }
        Ok(())
    }

    pub fn quorum(&self) -> usize {
        self.members.len() / 2 + 1
    }

    pub fn contains(&self, device: &str) -> bool {
        self.members.iter().any(|member| member.device == device)
    }
}
