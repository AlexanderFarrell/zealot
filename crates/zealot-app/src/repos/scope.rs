use std::fmt::Debug;

use zealot_domain::{
    common::id::Id,
    scope::{Scope, ScopeMember, ScopeMembership, ScopeRole},
};

use crate::repos::common::RepoError;

/// Scopes and their members (Sync v2, Design §2). Row queries elsewhere filter
/// by "a scope the caller is a member of" in SQL; this repo manages the
/// scopes and memberships themselves.
pub trait ScopeRepo: Debug + Send + Sync {
    /// Every scope the user belongs to, with their role, oldest first.
    fn list_scopes_for_account(&self, account_id: &Id) -> Result<Vec<ScopeMembership>, RepoError>;
    /// The user's home scope: the oldest scope they own. New rows land here.
    fn get_home_scope(&self, account_id: &Id) -> Result<Option<Scope>, RepoError>;
    /// Creates a scope owned by `owner`.
    fn create_scope(&self, name: &str, owner: &Id) -> Result<Scope, RepoError>;
    fn rename_scope(&self, scope_id: &Id, name: &str) -> Result<(), RepoError>;
    fn list_members(&self, scope_id: &Id) -> Result<Vec<ScopeMember>, RepoError>;
    /// The user's role in the scope, or `None` when they are not a member.
    fn get_role(&self, scope_id: &Id, account_id: &Id) -> Result<Option<ScopeRole>, RepoError>;
    /// Adds the user to the scope, or changes their role if already a member.
    fn set_member(&self, scope_id: &Id, account_id: &Id, role: ScopeRole) -> Result<(), RepoError>;
    fn remove_member(&self, scope_id: &Id, account_id: &Id) -> Result<(), RepoError>;
}
