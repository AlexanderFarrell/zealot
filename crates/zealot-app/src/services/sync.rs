//! ID leases, promotion and the wire's system names (Sync v2, Design §1).

use std::sync::Arc;

use zealot_domain::account::Account;

use crate::{
    repos::{
        common::RepoError,
        sync::{IdCounter, IdLease, LEASE_SIZE, NodeRole, PROMOTION_JUMP, SyncRepo},
    },
    sync::SystemNames,
};

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// A lease belongs to one user's device, so it needs a device key.
    #[error("an ID lease is issued to a device key, not a browser session")]
    NoDevice,
    /// Only the hub owns the counter.
    #[error("this server is a replica; ask its hub for ID leases")]
    NotHub,
    #[error(transparent)]
    Repo(#[from] RepoError),
}

#[derive(Debug)]
pub struct SyncService {
    repo: Arc<dyn SyncRepo>,
}

impl SyncService {
    pub fn new(repo: &Arc<dyn SyncRepo>) -> Self {
        Self {
            repo: Arc::clone(repo),
        }
    }

    pub fn id_counter(&self) -> Result<IdCounter, SyncError> {
        Ok(self.repo.id_counter()?)
    }

    /// On the hub: a lease of [`LEASE_SIZE`] IDs for the caller's device.
    pub fn issue_lease(
        &self,
        account: &Account,
        device: Option<&str>,
    ) -> Result<IdLease, SyncError> {
        let device = device.ok_or(SyncError::NoDevice)?;
        if self.repo.id_counter()?.role != NodeRole::Hub {
            return Err(SyncError::NotHub);
        }
        Ok(self
            .repo
            .issue_lease(&account.account_id, device, LEASE_SIZE)?)
    }

    /// On a replica: keep a lease the hub issued.
    pub fn install_lease(&self, lease: &IdLease) -> Result<(), SyncError> {
        Ok(self.repo.install_lease(lease.start_id, lease.end_id)?)
    }

    /// Make this database the hub (R19). Its counter jumps
    /// [`PROMOTION_JUMP`] past the highest ID it holds. Returns the new
    /// counter.
    pub fn promote(&self) -> Result<i64, SyncError> {
        Ok(self.repo.promote(PROMOTION_JUMP)?)
    }

    /// This install's system types and kinds, for the wire.
    pub fn system_names(&self) -> Result<SystemNames, SyncError> {
        Ok(SystemNames::new(
            &self.repo.system_types()?,
            &self.repo.system_kinds()?,
        ))
    }
}
