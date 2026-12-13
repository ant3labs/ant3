//! Limits for scoped device sharing.

pub const SHARED_JSON_BYTES: usize = ant3_domain::limits::HTTP_JSON_BYTES;
pub const SHARED_CONNECT_SECONDS: u64 = 2;
pub const SHARED_READ_SECONDS: u64 = 120;

// Device sharing
pub const PAIRING_ROUTES: usize = 8;
pub const ROUTE_ENDPOINT_BYTES: usize = 512;
pub const DISCOVERED_ROUTES: usize = 64;
pub const DEVICE_SESSION_SECONDS: i64 = 365 * 24 * 60 * 60;
pub const PAIRING_INVITE_MIN_SECONDS: i64 = 60;
pub const PAIRING_INVITE_MAX_SECONDS: i64 = 3_600;
pub const PAIRING_LINK_BYTES: usize = 8_192;
