//! Item history, restore, and rollback by user (`/history`).

use serde_json::{Value, json};

use crate::{ApiError, ZealotClient, api::seg};

impl ZealotClient {
    /// An item's history, newest change first: `{item_id, entries}`.
    pub async fn item_history(&self, item_id: i64) -> Result<Value, ApiError> {
        self.get(&format!("/history/item/{item_id}")).await
    }

    /// Restore from a revision. `mode` is `version` (the row as it was right
    /// after that change) or `field` (only that field, as it was before it).
    pub async fn restore_revision(&self, revision_id: i64, mode: &str) -> Result<Value, ApiError> {
        self.post(
            &format!("/history/revision/{revision_id}/restore"),
            &json!({ "mode": mode }),
        )
        .await
    }

    /// Preview undoing everything `user` changed since `since` (milliseconds
    /// or RFC 3339). Nothing changes.
    pub async fn rollback_preview(&self, user: &str, since: &str) -> Result<Value, ApiError> {
        self.get(&format!(
            "/history/rollback?user={}&since={}",
            seg(user),
            seg(since)
        ))
        .await
    }

    /// Run the rollback the preview describes.
    pub async fn rollback_apply(&self, user: &str, since: &str) -> Result<Value, ApiError> {
        self.post("/history/rollback", &json!({ "user": user, "since": since }))
            .await
    }
}

/// Read a rollback start as typed by a person: milliseconds, RFC 3339,
/// `YYYY-MM-DD HH:MM[:SS]`, `YYYY-MM-DD`, or `HH:MM` (today), the last three
/// in this machine's local time. Returns milliseconds since the epoch.
pub fn parse_since_local(raw: &str) -> Result<i64, String> {
    use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
    let raw = raw.trim();
    if let Ok(ms) = raw.parse::<i64>() {
        return Ok(ms);
    }
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Ok(t.timestamp_millis());
    }
    let local = |naive: NaiveDateTime| {
        Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|t| t.timestamp_millis())
            .ok_or_else(|| format!("{raw} does not exist in local time"))
    };
    for format in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(raw, format) {
            return local(naive);
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return local(date.and_time(NaiveTime::MIN));
    }
    if let Ok(time) = NaiveTime::parse_from_str(raw, "%H:%M") {
        return local(Local::now().date_naive().and_time(time));
    }
    Err(format!(
        "can't read '{raw}' as a time: use YYYY-MM-DD HH:MM, YYYY-MM-DD, HH:MM, or RFC 3339"
    ))
}

#[cfg(test)]
mod tests {
    use super::parse_since_local;

    #[test]
    fn reads_the_forms_people_type() {
        assert_eq!(parse_since_local("1700000000000"), Ok(1_700_000_000_000));
        assert_eq!(parse_since_local("2026-11-19T14:00:00Z"), Ok(1_795_096_800_000));
        let day = parse_since_local("2026-11-19").unwrap();
        let two = parse_since_local("2026-11-19 14:00").unwrap();
        assert_eq!(two - day, 14 * 3600 * 1000);
        assert!(parse_since_local("14:00").is_ok());
        assert!(parse_since_local("yesterday-ish").is_err());
    }
}
