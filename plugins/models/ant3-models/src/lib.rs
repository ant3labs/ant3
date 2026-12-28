//! Model provider plugin, with protocol codecs and shared transport.
mod anthropic;
mod bailian_decision;
mod catalog;
mod config;
mod discovery;
mod errors;
mod openai_compatible;
mod openai_responses;
mod plugin;
mod provider;
mod streaming;
mod transport;
mod wire;
pub use bailian_decision::DecisionTransport;

pub use catalog::Models;
pub use discovery::DiscoveredModel;
pub use config::{ModelOptions, valid_reasoning_effort};
pub use plugin::plugin;
pub use provider::Provider;

mod protocol;
pub use protocol::Protocol;
pub mod limits;
