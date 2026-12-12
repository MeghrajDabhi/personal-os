//! Personal OS AI client.
//!
//! * The user brings their own provider and API key.
//! * Keys live in a root-only credential store, never in the configuration file
//!   and never in a log line.
//! * Two wire formats are supported natively (OpenAI-compatible and Anthropic
//!   Messages); anything else can be reached through an OpenAI-compatible
//!   endpoint.
//! * The agent proposes *plans*, it does not execute anything: execution always
//!   goes through the broker's typed operations.

pub mod client;
pub mod credentials;
pub mod planner_bridge;
pub mod provider;

pub use client::{complete, test_connection, ChatRequest};
pub use credentials::{CredentialStore, SecretString};
pub use planner_bridge::{evolution_prompt, propose_plan};
pub use provider::{AiConfig, ProviderConfig, ProviderKind};
