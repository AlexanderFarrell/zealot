use crate::db::PgDb;
use zealot_app::repos::meta::MetaRepo;

#[derive(Debug)]
pub struct MetaPostgresRepo {
    pool: PgDb,
}

impl MetaPostgresRepo {
    pub fn new(pool: impl Into<PgDb>) -> Self {
        Self { pool: pool.into() }
    }
}

impl MetaRepo for MetaPostgresRepo {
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
