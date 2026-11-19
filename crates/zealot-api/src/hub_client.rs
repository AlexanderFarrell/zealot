//! The replica's HTTP client for its hub (Sync v2, Z-E17-006).
//!
//! Configured from the environment until the daemon (Z-E17-007) keeps keys
//! in the OS keychain:
//!
//! - `ZEALOT_HUB_URL`: the hub's base URL, e.g. `https://zealot.example`.
//! - `ZEALOT_HUB_KEYS`: one hub key per local user, `<account id>=<key>`,
//!   comma separated. Each user's change sets are pushed under their own
//!   key (Spec R20a); the first key pulls.

use std::collections::HashMap;

use zealot_app::{
    services::sync::{HubError, HubPort},
    sync::{PullPage, PushRequest, PushResponse, PushResult, WireChangeSet},
};

pub struct HttpHub {
    client: reqwest::Client,
    url: String,
    keys: HashMap<i64, String>,
    pull_key: String,
}

impl HttpHub {
    pub fn new(url: &str, keys: Vec<(i64, String)>) -> Result<Self, String> {
        let pull_key = keys
            .first()
            .map(|(_, k)| k.clone())
            .ok_or("no hub keys configured")?;
        Ok(Self {
            client: reqwest::Client::new(),
            url: url.trim_end_matches('/').to_string(),
            keys: keys.into_iter().collect(),
            pull_key,
        })
    }

    pub fn from_env() -> Result<Self, String> {
        let url = std::env::var("ZEALOT_HUB_URL")
            .map_err(|_| "this server has no hub: set ZEALOT_HUB_URL and ZEALOT_HUB_KEYS")?;
        let raw = std::env::var("ZEALOT_HUB_KEYS").unwrap_or_default();
        Self::new(&url, parse_keys(&raw)?)
    }
}

/// `1=zk_abc, 7=zk_def` as (account, key) pairs, in order.
pub fn parse_keys(raw: &str) -> Result<Vec<(i64, String)>, String> {
    raw.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (account, key) = pair.split_once('=').ok_or_else(|| {
                format!("ZEALOT_HUB_KEYS entry {pair:?} is not <account id>=<key>")
            })?;
            let account = account
                .trim()
                .parse()
                .map_err(|_| format!("ZEALOT_HUB_KEYS: {account:?} is not an account id"))?;
            Ok((account, key.trim().to_string()))
        })
        .collect()
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
}

async fn answer<T: serde::de::DeserializeOwned>(
    sent: Result<reqwest::Response, reqwest::Error>,
) -> Result<T, HubError> {
    let response = sent.map_err(|e| HubError::Unreachable(e.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(HubError::Refused(format!("{status}: {body}")));
    }
    response
        .json()
        .await
        .map_err(|e| HubError::Unreachable(format!("bad answer: {e}")))
}

impl HubPort for HttpHub {
    fn push(
        &self,
        account_id: i64,
        change_sets: &[WireChangeSet],
    ) -> Result<Vec<PushResult>, HubError> {
        let key = self
            .keys
            .get(&account_id)
            .ok_or(HubError::NoKey(account_id))?;
        let body = PushRequest {
            change_sets: change_sets.to_vec(),
        };
        block(async {
            let sent = self
                .client
                .post(format!("{}/sync/push", self.url))
                .header("X-API-Key", key)
                .json(&body)
                .send()
                .await;
            answer::<PushResponse>(sent).await.map(|r| r.results)
        })
    }

    fn pull(&self, scope_id: i64, after: i64, limit: i64) -> Result<PullPage, HubError> {
        block(async {
            let sent = self
                .client
                .get(format!("{}/sync/pull", self.url))
                .query(&[("scope", scope_id), ("after", after), ("limit", limit)])
                .header("X-API-Key", &self.pull_key)
                .send()
                .await;
            answer(sent).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::parse_keys;

    #[test]
    fn keys_parse_in_order() {
        assert_eq!(
            parse_keys(" 1=zk_a, 7 = zk_b ").unwrap(),
            vec![(1, "zk_a".to_string()), (7, "zk_b".to_string())]
        );
        assert!(parse_keys("alexander=zk").is_err());
        assert!(parse_keys("1").is_err());
    }
}
