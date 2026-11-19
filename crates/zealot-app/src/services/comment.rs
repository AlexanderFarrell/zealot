//! Stores and handles comments for items, allowing
//! information to be added in small events, or
//! light information.

use std::sync::Arc;

use zealot_domain::{
    account::Account,
    comment::{AddCommentDto, Comment, CommentCore, UpdateCommentDto},
    common::id::Id,
};

use crate::{
    ports::events::{EventPort, ZealotEvent},
    repos::{comment::CommentRepo, common::RepoError, revision::SyncTable},
};

use super::item::ItemService;

#[derive(Debug)]
pub struct CommentService {
    repo: Arc<dyn CommentRepo>,
    item_service: Arc<ItemService>,
    event_port: Arc<dyn EventPort>,
}

#[derive(Debug, thiserror::Error)]
pub enum CommentServiceError {
    #[error("not found")]
    NotFound,

    #[error("unauthorized")]
    Unauthorized,

    #[error("repo error: {0}")]
    Repo(#[from] RepoError),
}

impl CommentService {
    pub fn new(
        repo: &Arc<dyn CommentRepo>,
        item_service: &Arc<ItemService>,
        event_port: &Arc<dyn EventPort>,
    ) -> Self {
        Self {
            repo: repo.clone(),
            item_service: item_service.clone(),
            event_port: event_port.clone(),
        }
    }

    fn hydrate(
        &self,
        core: CommentCore,
        account: &Account,
    ) -> Result<Comment, CommentServiceError> {
        let item = self
            .item_service
            .get_item_by_id(&core.item_id, account)
            .map_err(|_| CommentServiceError::NotFound)?
            .ok_or(CommentServiceError::NotFound)?;

        Ok(Comment {
            comment_id: core.comment_id,
            item,
            timestamp: core.timestamp,
            content: core.content,
        })
    }

    fn hydrate_many(
        &self,
        cores: Vec<CommentCore>,
        account: &Account,
    ) -> Result<Vec<Comment>, CommentServiceError> {
        cores
            .into_iter()
            .map(|c| self.hydrate(c, account))
            .collect()
    }

    /// Gets all comments on a particular day for all items.
    pub async fn get_for_day(
        &self,
        day: &chrono::NaiveDate,
        account: &Account,
    ) -> Result<Vec<Comment>, CommentServiceError> {
        let cores = self.repo.get_for_day(day, &account.account_id)?;
        self.hydrate_many(cores, account)
    }

    /// Gets all comments for a particular item on all days.
    pub async fn get_for_item(
        &self,
        item_id: &Id,
        account: &Account,
    ) -> Result<Vec<Comment>, CommentServiceError> {
        let cores = self.repo.get_for_item(item_id, &account.account_id)?;
        self.hydrate_many(cores, account)
    }

    pub async fn add_comment(
        &self,
        dto: &AddCommentDto,
        account: &Account,
    ) -> Result<Option<Comment>, CommentServiceError> {
        let cs = self.item_service.change_sets();
        cs.run(account, || match self.repo.add_comment(dto, &account.account_id)? {
            Some(core) => {
                cs.created(SyncTable::Comment, core.comment_id)?;
                let comment = self.hydrate(core, account)?;
                tracing::info!(account_id = ?account.account_id, comment_id = ?comment.comment_id, item_id = ?comment.item.item_id, "comment added");
                self.event_port.emit(ZealotEvent::CommentAdded {
                    account_id: account.account_id,
                    edited_at: crate::change_set::edited_at_ms(),
                    item_id: comment.item.item_id,
                    comment: comment.clone(),
                });
                Ok(Some(comment))
            }
            None => Ok(None),
        })
    }

    pub async fn update_comment(
        &self,
        dto: &UpdateCommentDto,
        account: &Account,
    ) -> Result<Option<Comment>, CommentServiceError> {
        let cs = self.item_service.change_sets();
        cs.run(account, || {
            if let Ok(comment_id) = Id::try_from(dto.comment_id) {
                cs.touch(SyncTable::Comment, &[comment_id])?;
            }
            match self.repo.update_comment(dto, &account.account_id)? {
                Some(core) => {
                    let comment = self.hydrate(core, account)?;
                    tracing::info!(account_id = ?account.account_id, comment_id = ?comment.comment_id, "comment updated");
                    Ok(Some(comment))
                }
                None => Ok(None),
            }
        })
    }

    pub async fn delete_comment(
        &self,
        comment_id: &Id,
        account: &Account,
    ) -> Result<(), CommentServiceError> {
        let cs = self.item_service.change_sets();
        cs.run(account, || {
            cs.touch(SyncTable::Comment, &[*comment_id])?;
            self.repo.delete_comment(comment_id, &account.account_id)?;
            tracing::info!(account_id = ?account.account_id, ?comment_id, "comment deleted");
            Ok(())
        })
    }
}
