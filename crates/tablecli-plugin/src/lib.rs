//! Plugins for tablecli: adapters that run as separate processes.
//!
//! - [`server::main`] / [`server::serve`]: turn any [`tablecli_core::Adapter`]
//!   into a plugin executable.
//! - [`host::PluginAdapter`]: a plugin executable presented to tablecli as an
//!   ordinary adapter.
//! - [`discover`]: finding plugin executables.
//!
//! The protocol (v1: JSON lines over stdin/stdout) is specified in
//! `docs/plugins.md`, so plugins can be written in any language.

pub mod discover;
pub mod host;
pub mod server;
mod wire;

pub use wire::{
    PLUGIN_ARG, PROTOCOL, entries_from_json, entries_to_json, path_to_json, value_from_json,
    value_to_json,
};
