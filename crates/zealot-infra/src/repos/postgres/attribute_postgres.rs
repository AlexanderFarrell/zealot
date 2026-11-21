use std::collections::HashMap;

use serde_json::Value;
use crate::db::PgDb;
use zealot_app::repos::{attribute::AttributeRepo, common::RepoError};
use zealot_domain::{
    attribute::{
        AddAttributeKindDto, AttributeBaseScalarType, AttributeBaseType, AttributeKind,
        AttributeKindSpec, UpdateAttributeKindDto,
    },
    common::id::Id,
};

#[derive(Debug)]
pub struct AttributePostgresRepo {
    pool: PgDb,
}

impl AttributePostgresRepo {
    pub fn new(pool: impl Into<PgDb>) -> Self {
        Self { pool: pool.into() }
    }
}

#[derive(sqlx::FromRow)]
struct AttributeKindRow {
    kind_id: i64,
    account_id: Option<i64>,
    key: String,
    description: String,
    base_type: String,
    config: serde_json::Value,
    is_system: bool,
}

fn parse_scalar_type(s: &str) -> Option<AttributeBaseScalarType> {
    match s {
        "text" => Some(AttributeBaseScalarType::Text),
        "integer" => Some(AttributeBaseScalarType::Integer),
        "decimal" => Some(AttributeBaseScalarType::Decimal),
        "date" => Some(AttributeBaseScalarType::Date),
        "week" => Some(AttributeBaseScalarType::Week),
        "dropdown" => Some(AttributeBaseScalarType::Dropdown),
        "boolean" => Some(AttributeBaseScalarType::Boolean),
        "item" => Some(AttributeBaseScalarType::Item),
        "email" => Some(AttributeBaseScalarType::Email),
        "telephone" => Some(AttributeBaseScalarType::Telephone),
        "url" => Some(AttributeBaseScalarType::Url),
        "media" => Some(AttributeBaseScalarType::Media),
        "place" => Some(AttributeBaseScalarType::Place),
        _ => None,
    }
}

fn scalar_type_to_str(t: &AttributeBaseScalarType) -> &'static str {
    match t {
        AttributeBaseScalarType::Text => "text",
        AttributeBaseScalarType::Integer => "integer",
        AttributeBaseScalarType::Decimal => "decimal",
        AttributeBaseScalarType::Date => "date",
        AttributeBaseScalarType::Week => "week",
        AttributeBaseScalarType::Dropdown => "dropdown",
        AttributeBaseScalarType::Boolean => "boolean",
        AttributeBaseScalarType::Item => "item",
        AttributeBaseScalarType::Email => "email",
        AttributeBaseScalarType::Telephone => "telephone",
        AttributeBaseScalarType::Url => "url",
        AttributeBaseScalarType::Media => "media",
        AttributeBaseScalarType::Place => "place",
    }
}

fn row_to_attribute_kind(row: AttributeKindRow) -> Result<AttributeKind, RepoError> {
    let config = &row.config;

    let (base_type, spec) = match row.base_type.as_str() {
        "text" => {
            let min_len = config
                .get("min_len")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let max_len = config
                .get("max_len")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let pattern = config
                .get("pattern")
                .and_then(|v| v.as_str())
                .map(String::from);
            (
                AttributeBaseType::Scalar(AttributeBaseScalarType::Text),
                AttributeKindSpec::Text {
                    min_len,
                    max_len,
                    pattern,
                },
            )
        }
        "integer" => {
            let min = config.get("min").and_then(|v| v.as_i64());
            let max = config.get("max").and_then(|v| v.as_i64());
            (
                AttributeBaseType::Scalar(AttributeBaseScalarType::Integer),
                AttributeKindSpec::Integer { min, max },
            )
        }
        "decimal" => {
            let min = config.get("min").and_then(|v| v.as_f64());
            let max = config.get("max").and_then(|v| v.as_f64());
            (
                AttributeBaseType::Scalar(AttributeBaseScalarType::Decimal),
                AttributeKindSpec::Decimal { min, max },
            )
        }
        "date" => (
            AttributeBaseType::Scalar(AttributeBaseScalarType::Date),
            AttributeKindSpec::Date,
        ),
        "week" => (
            AttributeBaseType::Scalar(AttributeBaseScalarType::Week),
            AttributeKindSpec::Week,
        ),
        "dropdown" => {
            let values = config
                .get("values")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            (
                AttributeBaseType::Scalar(AttributeBaseScalarType::Dropdown),
                AttributeKindSpec::Dropdown { values },
            )
        }
        "boolean" => (
            AttributeBaseType::Scalar(AttributeBaseScalarType::Boolean),
            AttributeKindSpec::Boolean,
        ),
        "item" => (
            AttributeBaseType::Scalar(AttributeBaseScalarType::Item),
            AttributeKindSpec::Item,
        ),
        "email" => (
            AttributeBaseType::Scalar(AttributeBaseScalarType::Email),
            AttributeKindSpec::Email,
        ),
        "telephone" => (
            AttributeBaseType::Scalar(AttributeBaseScalarType::Telephone),
            AttributeKindSpec::Telephone,
        ),
        "url" => (
            AttributeBaseType::Scalar(AttributeBaseScalarType::Url),
            AttributeKindSpec::Url,
        ),
        "media" => (
            AttributeBaseType::Scalar(AttributeBaseScalarType::Media),
            AttributeKindSpec::Media,
        ),
        "place" => (
            AttributeBaseType::Scalar(AttributeBaseScalarType::Place),
            AttributeKindSpec::Place,
        ),
        "list" => {
            let inner_type_str = config
                .get("list_type")
                .and_then(|v| v.as_str())
                .unwrap_or("text");
            let inner = parse_scalar_type(inner_type_str).unwrap_or(AttributeBaseScalarType::Text);
            // Elements are validated with the inner type's own spec (dropdown values, min/max, ...),
            // so build it from the same config; this is what makes a list of dropdowns a multi-select.
            let inner_kind = row_to_attribute_kind(AttributeKindRow {
                kind_id: row.kind_id,
                account_id: row.account_id,
                key: String::new(),
                description: String::new(),
                base_type: scalar_type_to_str(&inner).to_string(),
                config: row.config.clone(),
                is_system: row.is_system,
            })?;
            (AttributeBaseType::List(inner), inner_kind.spec)
        }
        other => {
            return Err(RepoError::DatabaseError {
                err: format!("unknown base_type: {}", other),
            });
        }
    };

    let kind_id = Id::try_from(row.kind_id as i64)
        .map_err(|e| RepoError::DatabaseError { err: e.to_string() })?;

    let mut kind = AttributeKind {
        kind_id,
        is_system: row.is_system,
        key: row.key,
        description: row.description,
        base_type,
        spec,
        default: None,
    };
    // Stored defaults were validated on write; one that no longer parses is dropped rather than failing the read.
    kind.default = kind.parse_default(config).ok().flatten();
    Ok(kind)
}

#[allow(dead_code)]
fn spec_to_config(spec: &AttributeKindSpec) -> Value {
    match spec {
        AttributeKindSpec::Text {
            min_len,
            max_len,
            pattern,
        } => {
            let mut m = serde_json::Map::new();
            if let Some(v) = min_len {
                m.insert("min_len".into(), Value::Number((*v as u64).into()));
            }
            if let Some(v) = max_len {
                m.insert("max_len".into(), Value::Number((*v as u64).into()));
            }
            if let Some(v) = pattern {
                m.insert("pattern".into(), Value::String(v.clone()));
            }
            Value::Object(m)
        }
        AttributeKindSpec::Integer { min, max } => {
            let mut m = serde_json::Map::new();
            if let Some(v) = min {
                m.insert("min".into(), Value::Number((*v).into()));
            }
            if let Some(v) = max {
                m.insert("max".into(), Value::Number((*v).into()));
            }
            Value::Object(m)
        }
        AttributeKindSpec::Decimal { min, max } => {
            let mut m = serde_json::Map::new();
            if let Some(v) = min {
                m.insert(
                    "min".into(),
                    Value::Number(serde_json::Number::from_f64(*v).unwrap_or(0.into())),
                );
            }
            if let Some(v) = max {
                m.insert(
                    "max".into(),
                    Value::Number(serde_json::Number::from_f64(*v).unwrap_or(0.into())),
                );
            }
            Value::Object(m)
        }
        AttributeKindSpec::Dropdown { values } => {
            let arr: Vec<Value> = values.iter().map(|v| Value::String(v.clone())).collect();
            let mut m = serde_json::Map::new();
            m.insert("values".into(), Value::Array(arr));
            Value::Object(m)
        }
        AttributeKindSpec::List { list_type } => {
            let inner_str = match list_type {
                AttributeBaseType::List(t) => scalar_type_to_str(t),
                AttributeBaseType::Scalar(t) => scalar_type_to_str(t),
            };
            let mut m = serde_json::Map::new();
            m.insert("list_type".into(), Value::String(inner_str.into()));
            Value::Object(m)
        }
        _ => Value::Object(serde_json::Map::new()),
    }
}

impl AttributeRepo for AttributePostgresRepo {
    fn get_attribute_kind(
        &self,
        key: &str,
        account_id: &Id,
    ) -> Result<Option<AttributeKind>, RepoError> {
        let account_id_val = i64::from(*account_id);
        let key = key.to_string();
        let pool = self.pool.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                sqlx::query_as::<_, AttributeKindRow>(
                    "SELECT kind_id, account_id, key, description, base_type, config, is_system
                     FROM attribute_kind
                     WHERE key = $1 AND ((scope_id IN (SELECT scope_id FROM scope_member WHERE account_id = $2) AND deleted IS NULL) OR is_system = true)",
                )
                .bind(&key)
                .bind(account_id_val)
                .fetch_optional(&pool)
                .await
                .map_err(RepoError::from)?
                .map(row_to_attribute_kind)
                .transpose()
            })
        })
    }

    fn get_attribute_kind_by_id(
        &self,
        id: &Id,
        account_id: &Id,
    ) -> Result<Option<AttributeKind>, RepoError> {
        let id_val = i64::from(*id);
        let account_id_val = i64::from(*account_id);
        let pool = self.pool.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                sqlx::query_as::<_, AttributeKindRow>(
                    "SELECT kind_id, account_id, key, description, base_type, config, is_system
                     FROM attribute_kind
                     WHERE kind_id = $1 AND ((scope_id IN (SELECT scope_id FROM scope_member WHERE account_id = $2) AND deleted IS NULL) OR is_system = true)",
                )
                .bind(id_val)
                .bind(account_id_val)
                .fetch_optional(&pool)
                .await
                .map_err(RepoError::from)?
                .map(row_to_attribute_kind)
                .transpose()
            })
        })
    }

    fn get_attribute_kinds_for_user(
        &self,
        account_id: &Id,
    ) -> Result<HashMap<String, AttributeKind>, RepoError> {
        let account_id_val = i64::from(*account_id);
        let pool = self.pool.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                let rows = sqlx::query_as::<_, AttributeKindRow>(
                    "SELECT kind_id, account_id, key, description, base_type, config, is_system
                     FROM attribute_kind
                     WHERE (scope_id IN (SELECT scope_id FROM scope_member WHERE account_id = $1) AND deleted IS NULL) OR is_system = true",
                )
                .bind(account_id_val)
                .fetch_all(&pool)
                .await
                .map_err(RepoError::from)?;

                let mut result = HashMap::new();
                for row in rows {
                    let key = row.key.clone();
                    let kind = row_to_attribute_kind(row)?;
                    result.insert(key, kind);
                }
                Ok(result)
            })
        })
    }

    fn preview_attribute_kind(
        &self,
        key: &str,
        base_type: &str,
        config: &Value,
    ) -> Result<AttributeKind, RepoError> {
        row_to_attribute_kind(AttributeKindRow {
            kind_id: 0,
            account_id: None,
            key: key.to_string(),
            description: String::new(),
            base_type: base_type.to_string(),
            config: config.clone(),
            is_system: false,
        })
    }

    fn add_attribute_kind(
        &self,
        dto: &AddAttributeKindDto,
        account_id: &Id,
    ) -> Result<Option<AttributeKind>, RepoError> {
        let account_id_val = i64::from(*account_id);
        let key = dto.key.clone();
        let description = dto.description.clone();
        let base_type = dto.base_type.clone();
        let config = serde_json::to_value(&dto.config).unwrap_or(Value::Object(Default::default()));
        let pool = self.pool.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                // A deleted kind with this key in the home scope comes back,
                // keeping its ID, instead of colliding with the unique key.
                let revived = sqlx::query_as::<_, AttributeKindRow>(
                    "UPDATE attribute_kind
                     SET description = $3, base_type = $4, config = $5::jsonb, deleted = NULL
                     WHERE kind_id = (SELECT kind_id FROM attribute_kind
                                      WHERE key = $2 AND deleted IS NOT NULL
                                        AND scope_id = (SELECT scope_id FROM scope_member WHERE account_id = $1 AND role IN ('owner', 'editor') ORDER BY role = 'owner' DESC, scope_id LIMIT 1)
                                      ORDER BY kind_id DESC LIMIT 1)
                     RETURNING kind_id, account_id, key, description, base_type, config, is_system",
                )
                .bind(account_id_val)
                .bind(&key)
                .bind(&description)
                .bind(&base_type)
                .bind(&config)
                .fetch_optional(&pool)
                .await
                .map_err(RepoError::from)?;
                if let Some(row) = revived {
                    return row_to_attribute_kind(row).map(Some);
                }
                sqlx::query_as::<_, AttributeKindRow>(
                    "INSERT INTO attribute_kind (account_id, key, description, base_type, config, is_system, scope_id)
                     VALUES ($1, $2, $3, $4, $5::jsonb, false, (SELECT scope_id FROM scope_member WHERE account_id = $1 AND role IN ('owner', 'editor') ORDER BY role = 'owner' DESC, scope_id LIMIT 1))
                     RETURNING kind_id, account_id, key, description, base_type, config, is_system",
                )
                .bind(account_id_val)
                .bind(&key)
                .bind(&description)
                .bind(&base_type)
                .bind(&config)
                .fetch_optional(&pool)
                .await
                .map_err(RepoError::from)?
                .map(row_to_attribute_kind)
                .transpose()
            })
        })
    }

    fn update_attribute_kind(
        &self,
        dto: &UpdateAttributeKindDto,
        account_id: &Id,
    ) -> Result<Option<AttributeKind>, RepoError> {
        let account_id_val = i64::from(*account_id);
        let kind_id_val = dto.kind_id;
        let key = dto.key.clone();
        let description = dto.description.clone();
        let base_type = dto.base_type.clone();
        let config = dto
            .config
            .as_ref()
            .map(|c| serde_json::to_value(c).unwrap_or(Value::Object(Default::default())));
        let pool = self.pool.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                sqlx::query_as::<_, AttributeKindRow>(
                    "UPDATE attribute_kind
                     SET key = COALESCE($1, key),
                         description = COALESCE($2, description),
                         base_type = COALESCE($3, base_type),
                         config = COALESCE($4::jsonb, config)
                     WHERE kind_id = $5 AND (scope_id IN (SELECT scope_id FROM scope_member WHERE account_id = $6) AND deleted IS NULL)
                     RETURNING kind_id, account_id, key, description, base_type, config, is_system",
                )
                .bind(key)
                .bind(description)
                .bind(base_type)
                .bind(config)
                .bind(kind_id_val)
                .bind(account_id_val)
                .fetch_optional(&pool)
                .await
                .map_err(RepoError::from)?
                .map(row_to_attribute_kind)
                .transpose()
            })
        })
    }

    fn count_attribute_values_for_kind(
        &self,
        key: &str,
        account_id: &Id,
    ) -> Result<i64, RepoError> {
        let account_id_val = i64::from(*account_id);
        let key = key.to_string();
        let pool = self.pool.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                sqlx::query_scalar::<_, i64>(
                    "SELECT COUNT(*) FROM item WHERE (scope_id IN (SELECT scope_id FROM scope_member WHERE account_id = $2) AND deleted IS NULL) AND item_id IN (SELECT item_id FROM attribute WHERE key = $1 UNION SELECT item_id FROM attribute_list_value WHERE key = $1)",
                )
                .bind(&key)
                .bind(account_id_val)
                .fetch_one(&pool)
                .await
                .map_err(RepoError::from)
            })
        })
    }

    fn delete_attribute_values_for_kind(
        &self,
        key: &str,
        account_id: &Id,
    ) -> Result<(), RepoError> {
        let account_id_val = i64::from(*account_id);
        let key = key.to_string();
        let pool = self.pool.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                // Scalar values live in `attribute`, list values in `attribute_list_value`.
                let mut tx = pool.begin().await.map_err(RepoError::from)?;
                for table in ["attribute", "attribute_list_value"] {
                    sqlx::query(&format!(
                        "DELETE FROM {table} WHERE key = $1 AND item_id IN (SELECT item_id FROM item WHERE (scope_id IN (SELECT scope_id FROM scope_member WHERE account_id = $2) AND deleted IS NULL))"
                    ))
                    .bind(&key)
                    .bind(account_id_val)
                    .execute(&mut *tx)
                    .await
                    .map_err(RepoError::from)?;
                }
                tx.commit().await.map_err(RepoError::from)
            })
        })
    }

    fn delete_attribute_kind(&self, key: &str, account_id: &Id) -> Result<(), RepoError> {
        let account_id_val = i64::from(*account_id);
        let key = key.to_string();
        let pool = self.pool.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                sqlx::query("UPDATE attribute_kind SET deleted = extract(epoch from now())::bigint WHERE key = $1 AND (scope_id IN (SELECT scope_id FROM scope_member WHERE account_id = $2) AND deleted IS NULL)")
                    .bind(&key)
                    .bind(account_id_val)
                    .execute(&pool)
                    .await
                    .map(|_| ())
                    .map_err(RepoError::from)
            })
        })
    }

    fn find_deleted_attribute_kind(
        &self,
        key: &str,
        account_id: &Id,
    ) -> Result<Option<Id>, RepoError> {
        let account_id_val = i64::from(*account_id);
        let key = key.to_string();
        let pool = self.pool.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                let id: Option<i64> = sqlx::query_scalar(
                    "SELECT kind_id FROM attribute_kind
                     WHERE key = $2 AND deleted IS NOT NULL
                       AND scope_id = (SELECT scope_id FROM scope_member WHERE account_id = $1 AND role IN ('owner', 'editor') ORDER BY role = 'owner' DESC, scope_id LIMIT 1)
                     ORDER BY kind_id DESC LIMIT 1",
                )
                .bind(account_id_val)
                .bind(&key)
                .fetch_optional(&pool)
                .await
                .map_err(RepoError::from)?;
                id.map(|id| Id::try_from(id).map_err(|e| RepoError::DatabaseError { err: e.to_string() }))
                    .transpose()
            })
        })
    }

    fn item_ids_with_values_for_kind(
        &self,
        key: &str,
        account_id: &Id,
    ) -> Result<Vec<Id>, RepoError> {
        let account_id_val = i64::from(*account_id);
        let key = key.to_string();
        let pool = self.pool.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                let ids: Vec<i64> = sqlx::query_scalar(
                    "SELECT item_id FROM item WHERE (scope_id IN (SELECT scope_id FROM scope_member WHERE account_id = $2) AND deleted IS NULL) AND item_id IN (SELECT item_id FROM attribute WHERE key = $1 UNION SELECT item_id FROM attribute_list_value WHERE key = $1) ORDER BY item_id",
                )
                .bind(&key)
                .bind(account_id_val)
                .fetch_all(&pool)
                .await
                .map_err(RepoError::from)?;
                ids.into_iter()
                    .map(|id| Id::try_from(id).map_err(|e| RepoError::DatabaseError { err: e.to_string() }))
                    .collect()
            })
        })
    }
}
