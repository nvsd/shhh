//! Shhh's plugin system.
//!
//! Shhh is a small **nucleus** (the composer with drawers, transcription, conversational voice,
//! and the harness that runs everything else) plus **plugins** that do the actual work: drive
//! Chrome, drive the computer, talk on Discord or Google Messages, run coding agents.
//!
//! Every plugin, official or community, is described by the same [`Manifest`]:
//!
//! - a [`Category`] (Coding, Communications, Control, Productivity, Shopping, …) that the
//!   composer uses to group drawers and route voice requests;
//! - a [`Publisher`] (official or community);
//! - a [`Runtime`], which says how the nucleus talks to it: built into the binary, a coding
//!   agent over the Agent Client Protocol (ACP), a tool server over the Model Context
//!   Protocol (MCP), or a script. ACP and MCP plugins are plain subprocesses speaking JSON-RPC on
//!   stdin/stdout, so community plugins can be written in any language. `script` plugins are
//!   JavaScript run in Rune's confined Psychoscript VM, which is how a community plugin draws a
//!   drawer (`crates/shhh-plugin-script`);
//! - what it [`contribute`]s: drawers, commands, tools and voice intents, declared the same way
//!   whatever the runtime;
//! - the [`contract`] version it was written against. Minor versions only add.
//!
//! [`catalog::official`] lists the official plugins. [`Registry`] holds what turned-on plugins
//! add. [`lifecycle`] is the explicit state machine the harness steps each plugin through (off,
//! starting, running, backing off, failed).
//!
//! Nothing here depends on the UI, so the harness and tools can use it on their own.

#![forbid(unsafe_code)]

pub mod catalog;
pub mod contract;
pub mod contribute;
pub mod lifecycle;
mod manifest;
mod registry;

pub use contract::{ContractVersion, Support};
pub use contribute::Contributions;
pub use manifest::{Category, Manifest, ManifestError, PluginId, Publisher, Runtime, Stage};
pub use registry::Registry;
