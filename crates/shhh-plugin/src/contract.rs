//! The plugin contract's version.
//!
//! Every `plugin.json` names the contract it was written against: `"contract": "1.0"`. The rules
//! follow OpenCode's plugin contract:
//!
//! - **Minor versions only add.** A new contribution kind, a new optional field, a new category
//!   or runtime field. A plugin written for 1.0 runs unchanged on every 1.x Shhh.
//! - **A plugin for a newer minor still loads** on an older 1.x Shhh, with one warning. Fields
//!   and contribution kinds that Shhh doesn't know yet are ignored, never an error.
//! - **Only a new major version may remove or change the meaning of anything.** Shhh refuses a
//!   plugin whose major version differs from its own.
//!
//! What each minor added:
//!
//! - **1.1:** the `home` category.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// A contract version, `MAJOR.MINOR`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ContractVersion {
    pub major: u16,
    pub minor: u16,
}

impl ContractVersion {
    /// The contract this build of Shhh implements.
    pub const CURRENT: ContractVersion = ContractVersion { major: 1, minor: 1 };

    /// Whether this build of Shhh can run a plugin written for `self`.
    pub fn support(self) -> Support {
        let host = Self::CURRENT;
        if self.major != host.major {
            Support::WrongMajor
        } else if self.minor > host.minor {
            Support::NewerMinor
        } else {
            Support::Full
        }
    }
}

/// How well this build of Shhh supports a plugin's contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// Same major, same or older minor: everything it uses exists.
    Full,
    /// Same major, newer minor: it loads, with one warning; what Shhh doesn't know yet is ignored.
    NewerMinor,
    /// Another major version: it doesn't load.
    WrongMajor,
}

impl FromStr for ContractVersion {
    type Err = ContractError;

    fn from_str(text: &str) -> Result<Self, ContractError> {
        let bad = || ContractError(text.into());
        let (major, minor) = text.split_once('.').ok_or_else(bad)?;
        let part = |p: &str| {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            p.parse::<u16>().map_err(|_| bad())
        };
        Ok(ContractVersion {
            major: part(major)?,
            minor: part(minor)?,
        })
    }
}

impl TryFrom<String> for ContractVersion {
    type Error = ContractError;
    fn try_from(text: String) -> Result<Self, ContractError> {
        text.parse()
    }
}

impl From<ContractVersion> for String {
    fn from(version: ContractVersion) -> String {
        version.to_string()
    }
}

impl fmt::Display for ContractVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("contract version {0:?} must be MAJOR.MINOR, such as \"1.0\"")]
pub struct ContractError(Box<str>);
