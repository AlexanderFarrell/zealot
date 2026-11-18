//! Users and scopes (Sync v2, Design §2).
//!
//! A scope is a notebook: it owns items, types, attribute kinds, rules, time
//! blocks and statistics. Every user (an `account`) holds one role per scope
//! it belongs to. A person's first scope is their home scope, created with
//! them, and new rows they create land there.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::common::id::Id;

/// What a user is. Agents and the rules user have no password (Z-E17-004).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserKind {
    Person,
    Agent,
    Rules,
}

/// A user's role in one scope. The hub enforces it on push (Spec R5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScopeRole {
    Owner,
    Editor,
    Viewer,
}

#[derive(Debug, thiserror::Error)]
#[error("unknown {what}: {value}")]
pub struct ParseScopeValueError {
    what: &'static str,
    value: String,
}

impl UserKind {
    pub fn as_str(self) -> &'static str {
        match self {
            UserKind::Person => "person",
            UserKind::Agent => "agent",
            UserKind::Rules => "rules",
        }
    }
}

impl FromStr for UserKind {
    type Err = ParseScopeValueError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "person" => Ok(UserKind::Person),
            "agent" => Ok(UserKind::Agent),
            "rules" => Ok(UserKind::Rules),
            _ => Err(ParseScopeValueError {
                what: "user kind",
                value: s.to_string(),
            }),
        }
    }
}

impl fmt::Display for UserKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ScopeRole {
    pub fn as_str(self) -> &'static str {
        match self {
            ScopeRole::Owner => "owner",
            ScopeRole::Editor => "editor",
            ScopeRole::Viewer => "viewer",
        }
    }
}

impl FromStr for ScopeRole {
    type Err = ParseScopeValueError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "owner" => Ok(ScopeRole::Owner),
            "editor" => Ok(ScopeRole::Editor),
            "viewer" => Ok(ScopeRole::Viewer),
            _ => Err(ParseScopeValueError {
                what: "scope role",
                value: s.to_string(),
            }),
        }
    }
}

impl fmt::Display for ScopeRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub scope_id: Id,
    pub name: String,
}

/// A scope as one user sees it: the scope and that user's role in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeMembership {
    pub scope: Scope,
    pub role: ScopeRole,
}

/// A user as one scope sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeMember {
    pub account_id: Id,
    pub username: String,
    pub kind: UserKind,
    pub role: ScopeRole,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_kinds_round_trip_through_their_stored_names() {
        for role in [ScopeRole::Owner, ScopeRole::Editor, ScopeRole::Viewer] {
            assert_eq!(role.as_str().parse::<ScopeRole>().unwrap(), role);
        }
        for kind in [UserKind::Person, UserKind::Agent, UserKind::Rules] {
            assert_eq!(kind.as_str().parse::<UserKind>().unwrap(), kind);
        }
        assert!("admin".parse::<ScopeRole>().is_err());
        assert!("robot".parse::<UserKind>().is_err());
    }
}
