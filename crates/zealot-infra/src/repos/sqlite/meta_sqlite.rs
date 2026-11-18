use crate::db::SqliteDb;
use zealot_app::repos::meta::MetaRepo;

#[derive(Debug)]
pub struct MetaSqliteRepo {
    pool: SqliteDb,
}

impl MetaSqliteRepo {
    pub fn new(pool: impl Into<SqliteDb>) -> Self {
        Self { pool: pool.into() }
    }
}

impl MetaRepo for MetaSqliteRepo {
    fn backup(&self) -> Result<(), zealot_app::repos::common::RepoError> {
        todo!()
    }

    fn download(
        &self,
        target: zealot_app::repos::meta::MetaDownloadTarget,
    ) -> Result<(), zealot_app::repos::common::RepoError> {
        todo!()
    }

    fn upload(&self) -> Result<(), zealot_app::repos::common::RepoError> {
        todo!()
    }
}
