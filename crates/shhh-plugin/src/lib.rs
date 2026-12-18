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
//!   agent over the Agent Client Protocol (ACP), or a tool server over the Model Context
//!   Protocol (MCP). ACP and MCP plugins are plain subprocesses speaking JSON-RPC on
//!   stdin/stdout, so community plugins can be written in any language;
//! - the [`Permission`]s it needs, which map onto the macOS privacy prompts.
//!
//! [`catalog::official`] lists the official plugins. [`lifecycle`] is the explicit state machine
//! the harness steps each plugin through (off, starting, running, backing off, failed).
//!
//! Nothing here depends on the UI, so the harness and tools can use it on their own.

#![forbid(unsafe_code)]

pub mod catalog;
pub mod lifecycle;
mod manifest;

pub use manifest::{
    Category, Manifest, ManifestError, Permission, PluginId, Publisher, Runtime, Stage,
};
