use std::{collections::HashMap, fmt::Debug};

use zealot_domain::{
    attribute::{AddAttributeKindDto, AttributeKind, UpdateAttributeKindDto},
    common::id::Id,
};

use crate::repos::common::RepoError;

pub trait AttributeRepo: Debug + Send + Sync {
    fn get_attribute_kind(
        &self,
        key: &str,
        account_id: &Id,
    ) -> Result<Option<AttributeKind>, RepoError>;
    fn get_attribute_kind_by_id(
        &self,
        id: &Id,
        account_id: &Id,
    ) -> Result<Option<AttributeKind>, RepoError>;
    fn get_attribute_kinds_for_user(
        &self,
        account_id: &Id,
    ) -> Result<HashMap<String, AttributeKind>, RepoError>;
    /// Builds the kind a `base_type` and `config` describe without storing it, so callers can validate a config.
    fn preview_attribute_kind(
        &self,
        key: &str,
        base_type: &str,
        config: &serde_json::Value,
    ) -> Result<AttributeKind, RepoError>;
    fn add_attribute_kind(
        &self,
        dto: &AddAttributeKindDto,
        account_id: &Id,
    ) -> Result<Option<AttributeKind>, RepoError>;
    fn update_attribute_kind(
        &self,
        dto: &UpdateAttributeKindDto,
        account_id: &Id,
    ) -> Result<Option<AttributeKind>, RepoError>;
    fn count_attribute_values_for_kind(&self, key: &str, account_id: &Id)
    -> Result<i64, RepoError>;
    fn delete_attribute_values_for_kind(&self, key: &str, account_id: &Id)
    -> Result<(), RepoError>;
    /// Soft delete: the kind gets its `deleted` marker.
    fn delete_attribute_kind(&self, key: &str, account_id: &Id) -> Result<(), RepoError>;
    /// The deleted kind `add_attribute_kind` would bring back for this key.
    fn find_deleted_attribute_kind(&self, key: &str, account_id: &Id)
    -> Result<Option<Id>, RepoError>;
    /// Live items holding a value for this key.
    fn item_ids_with_values_for_kind(&self, key: &str, account_id: &Id)
    -> Result<Vec<Id>, RepoError>;
}
