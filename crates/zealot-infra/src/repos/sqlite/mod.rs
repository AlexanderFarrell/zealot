use std::sync::Arc;

use crate::db::SqliteDb;
use zealot_app::repos::ZealotRepos;

use crate::repos::sqlite::{
    account_sqlite::AccountSqliteRepo, attribute_sqlite::AttributeSqliteRepo,
    comment_sqlite::CommentSqliteRepo, item_attribute_value_sqlite::ItemAttributeValueSqliteRepo,
    item_external_link_sqlite::ItemExternalLinkSqliteRepo,
    item_heading_sqlite::ItemHeadingSqliteRepo, item_link_sqlite::ItemLinkSqliteRepo,
    item_sqlite::ItemSqliteRepo, item_type_sqlite::ItemTypeSqliteRepo,
    item_view_sqlite::ItemViewSqliteRepo, meta_sqlite::MetaSqliteRepo,
    repeat_sqlite::RepeatSqliteRepo, rule_sqlite::RuleSqliteRepo, scope_sqlite::ScopeSqliteRepo,
    session_sqlite::SessionSqliteRepo, statistic_sqlite::StatisticSqliteRepo,
    time_block_sqlite::TimeBlockSqliteRepo,
};

pub mod account_sqlite;
pub mod attribute_sqlite;
pub mod comment_sqlite;
pub mod item_attribute_value_sqlite;
pub mod item_external_link_sqlite;
pub mod item_heading_sqlite;
pub mod item_link_sqlite;
pub mod item_sqlite;
pub mod item_type_sqlite;
pub mod item_view_sqlite;
pub mod meta_sqlite;
pub mod repeat_sqlite;
pub mod revision_sqlite;
pub mod rule_sqlite;
pub mod scope_sqlite;
pub mod session_sqlite;
pub mod statistic_sqlite;
pub mod sync_sqlite;
pub mod time_block_sqlite;

pub fn get_sqlite_repos(pool: sqlx::SqlitePool) -> ZealotRepos {
    let pool = SqliteDb::new(pool);
    ZealotRepos {
        account: Arc::new(AccountSqliteRepo::new(pool.clone())),
        attribute: Arc::new(AttributeSqliteRepo::new(pool.clone())),
        comment: Arc::new(CommentSqliteRepo::new(pool.clone())),
        item: Arc::new(ItemSqliteRepo::new(pool.clone())),
        item_attribute_value: Arc::new(ItemAttributeValueSqliteRepo::new(pool.clone())),
        item_external_link: Arc::new(ItemExternalLinkSqliteRepo::new(pool.clone())),
        item_heading: Arc::new(ItemHeadingSqliteRepo::new(pool.clone())),
        item_link: Arc::new(ItemLinkSqliteRepo::new(pool.clone())),
        item_type: Arc::new(ItemTypeSqliteRepo::new(pool.clone())),
        item_view: Arc::new(ItemViewSqliteRepo::new(pool.clone())),
        meta: Arc::new(MetaSqliteRepo::new(pool.clone())),
        repeat: Arc::new(RepeatSqliteRepo::new(pool.clone())),
        revision: Arc::new(revision_sqlite::RevisionSqliteRepo::new(pool.clone())),
        rule: Arc::new(RuleSqliteRepo::new(pool.clone())),
        scope: Arc::new(ScopeSqliteRepo::new(pool.clone())),
        session: Arc::new(SessionSqliteRepo::new(pool.clone())),
        sync: Arc::new(sync_sqlite::SyncSqliteRepo::new(pool.clone())),
        statistic: Arc::new(StatisticSqliteRepo::new(pool.clone())),
        time_block: Arc::new(TimeBlockSqliteRepo::new(pool.clone())),
    }
}
