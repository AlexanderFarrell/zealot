use std::fmt::Debug;

use zealot_domain::{
    account::{Account, AgentUserDto, ApiKeyRecord, CreateAccountDto, KeyIssue},
    common::id::Id,
};

use crate::repos::common::RepoError;

pub trait AccountRepo: Debug + Send + Sync {
    /// The password hash of the person with this username. Agents and rules
    /// users have none, so they can't sign in with a password.
    fn get_password_hash_by_username(&self, username: &str) -> Result<Option<String>, RepoError>;
    fn get_account_by_id(&self, id: &Id) -> Result<Option<Account>, RepoError>;
    fn get_account_by_username(&self, username: &str) -> Result<Option<Account>, RepoError>;
    /// The account and key a key hash belongs to. A revoked key is gone, so
    /// it finds nothing.
    fn get_account_by_api_key(
        &self,
        key_hash: &str,
    ) -> Result<Option<(Account, ApiKeyRecord)>, RepoError>;
    /// Note that the key was just used. Writes at most once a minute per key.
    fn touch_api_key(&self, api_key_id: &Id) -> Result<(), RepoError>;
    fn add_account(&self, account: &CreateAccountDto) -> Result<Account, RepoError>;
    fn delete_account(&self, account_id: &Id) -> Result<(), RepoError>;
    /// Set a person's password hash, for an operator: a promoted hub's
    /// users came from a replica with no passwords (Spec R19).
    fn set_password_hash(&self, account_id: &Id, hash: &str) -> Result<(), RepoError>;
    /// Stores a key for the user on the named device; `issue` says what happens
    /// when the user already has a key there.
    fn insert_api_key(
        &self,
        account_id: &Id,
        key_hash: &str,
        device: &str,
        issue: KeyIssue,
    ) -> Result<ApiKeyRecord, RepoError>;
    /// The user's own keys.
    fn list_api_keys(&self, account_id: &Id) -> Result<Vec<ApiKeyRecord>, RepoError>;
    /// The Devices list: the owner's keys and those of every user in a scope
    /// they own (agents, other people).
    fn list_devices(&self, owner_id: &Id) -> Result<Vec<ApiKeyRecord>, RepoError>;
    /// Revokes a key that is the actor's own or belongs to a user in a scope
    /// the actor owns. Returns whether a key was revoked.
    fn delete_api_key_by_id(&self, api_key_id: &Id, account_id: &Id) -> Result<bool, RepoError>;
    /// Whether `owner_id` may manage `account_id`'s keys: it is themselves,
    /// or an agent in a scope they own.
    fn can_issue_for(&self, owner_id: &Id, account_id: &Id) -> Result<bool, RepoError>;
    /// Creates an agent user and makes it an editor of the owner's home scope.
    fn create_agent(&self, owner_id: &Id, username: &str) -> Result<Account, RepoError>;
    /// Agent users in scopes the owner owns.
    fn list_agents(&self, owner_id: &Id) -> Result<Vec<AgentUserDto>, RepoError>;
    /// The scope's rules user, which its rules write as. Made on first use
    /// for a scope created after the migration.
    fn rules_user(&self, scope_id: &Id) -> Result<Id, RepoError>;
    fn update_settings(
        &self,
        account_id: &Id,
        settings: &serde_json::Value,
    ) -> Result<(), RepoError>;
}
