use reqwest::{Client, Method, StatusCode, header};
use serde::{Serialize, de::DeserializeOwned};

use crate::error::ApiError;

/// A downloaded binary payload (media file, PDF/DOCX export).
#[derive(Debug, Clone)]
pub struct Download {
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
    /// Filename suggested by the server via Content-Disposition, if any.
    pub filename: Option<String>,
}

/// Whether `url` points at this machine: `localhost`, `127.0.0.0/8` or `[::1]`.
pub fn is_loopback_url(url: &str) -> bool {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let host = if let Some(v6) = host.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        host.split(':').next().unwrap_or("")
    };
    let host = host.to_ascii_lowercase();
    host == "localhost"
        || host == "::1"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod loopback_tests {
    use super::is_loopback_url;

    #[test]
    fn loopback_urls() {
        for url in [
            "http://127.0.0.1:8457",
            "http://localhost:8457/api",
            "http://[::1]:8457",
            "http://127.0.0.2",
            "LOCALHOST",
        ] {
            assert!(is_loopback_url(url), "{url}");
        }
        for url in [
            "https://zealot.example.net/api",
            "http://10.0.0.1:8456",
            "http://localhost.example.com",
            "http://user@zealot.example",
        ] {
            assert!(!is_loopback_url(url), "{url}");
        }
    }
}

#[derive(Clone)]
pub struct ZealotClient {
    inner: Client,
    base_url: String,
    api_key: String,
    /// Sent as `X-Zealot-Client` so history shows which client made each
    /// edit (Z-E17-013 R8). Shared by clones: MCP learns its label from the
    /// handshake after the client is built.
    client_label: std::sync::Arc<std::sync::RwLock<Option<String>>>,
}

impl ZealotClient {
    pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            inner: Client::new(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            client_label: Default::default(),
        }
    }

    /// Label this client's requests (`cli`, `tui`, `mcp: claude-code`).
    pub fn with_client(self, label: impl Into<String>) -> Self {
        self.set_client(label);
        self
    }

    /// Change the label, for this client and its clones.
    pub fn set_client(&self, label: impl Into<String>) {
        *self.client_label.write().expect("client label lock") = Some(label.into());
    }

    /// Send a request. A daemon on this machine that doesn't answer gets a
    /// message saying so, never a silent fallback (Z-E17-013 R9).
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response, ApiError> {
        request.send().await.map_err(|e| {
            if e.is_connect() && self.is_local() {
                ApiError::DaemonDown
            } else {
                ApiError::Request(e)
            }
        })
    }

    pub fn client_label(&self) -> Option<String> {
        self.client_label.read().expect("client label lock").clone()
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Whether this client talks to a daemon on this machine (a loopback
    /// URL) rather than a server elsewhere.
    pub fn is_local(&self) -> bool {
        is_loopback_url(&self.base_url)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let request = self
            .inner
            .request(method, self.url(path))
            .header("X-API-Key", &self.api_key);
        match self.client_label() {
            Some(label) => request.header("X-Zealot-Client", label),
            None => request,
        }
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        let resp = self.send(self.request(Method::GET, path)).await?;
        self.parse(resp).await
    }

    pub async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ApiError> {
        let resp = self
            .send(self.request(Method::POST, path).json(body))
            .await?;
        self.parse(resp).await
    }

    pub async fn patch<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ApiError> {
        let resp = self
            .send(self.request(Method::PATCH, path).json(body))
            .await?;
        self.parse(resp).await
    }

    pub async fn put<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ApiError> {
        let resp = self
            .send(self.request(Method::PUT, path).json(body))
            .await?;
        self.parse(resp).await
    }

    pub async fn post_no_response<B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<(), ApiError> {
        let resp = self
            .send(self.request(Method::POST, path).json(body))
            .await?;
        Self::check_status(resp).await
    }

    /// POST with no request body and no meaningful response (e.g. rebuild-links
    /// returns JSON we may ignore, assign_type returns a bare status).
    pub async fn post_empty(&self, path: &str) -> Result<(), ApiError> {
        let resp = self.send(self.request(Method::POST, path)).await?;
        Self::check_status(resp).await
    }

    pub async fn put_no_response<B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<(), ApiError> {
        let resp = self
            .send(self.request(Method::PUT, path).json(body))
            .await?;
        Self::check_status(resp).await
    }

    pub async fn patch_no_response<B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<(), ApiError> {
        let resp = self
            .send(self.request(Method::PATCH, path).json(body))
            .await?;
        Self::check_status(resp).await
    }

    pub async fn delete(&self, path: &str) -> Result<(), ApiError> {
        let resp = self.send(self.request(Method::DELETE, path)).await?;
        Self::check_status(resp).await
    }

    /// Download raw bytes (media files, exports). Captures Content-Type and the
    /// Content-Disposition filename when the server suggests one.
    pub async fn get_bytes(&self, path: &str) -> Result<Download, ApiError> {
        let resp = self.send(self.request(Method::GET, path)).await?;
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Err(ApiError::NotFound);
        }
        if !status.is_success() {
            let message = resp.text().await.unwrap_or_default();
            return Err(ApiError::Http { status, message });
        }
        let content_type = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(String::from);
        let filename = resp
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_disposition_filename);
        let bytes = resp.bytes().await?.to_vec();
        Ok(Download {
            bytes,
            content_type,
            filename,
        })
    }

    /// Upload a file as a multipart form (used by POST /media/{path}).
    pub async fn post_multipart(
        &self,
        path: &str,
        field_name: &str,
        filename: &str,
        bytes: Vec<u8>,
    ) -> Result<(), ApiError> {
        let part = reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string());
        let form = reqwest::multipart::Form::new().part(field_name.to_string(), part);
        let resp = self
            .request(Method::POST, path)
            .multipart(form)
            .send()
            .await?;
        Self::check_status(resp).await
    }

    /// Raw escape hatch: send an arbitrary request and return the response body
    /// text with its status. Used by `zealot api`.
    pub async fn raw(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<(StatusCode, String), ApiError> {
        let mut req = self.request(method, path);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let resp = self.send(req).await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        Ok((status, text))
    }

    async fn check_status(resp: reqwest::Response) -> Result<(), ApiError> {
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Err(ApiError::NotFound);
        }
        if !status.is_success() {
            let message = resp.text().await.unwrap_or_default();
            return Err(ApiError::Http { status, message });
        }
        Ok(())
    }

    async fn parse<T: DeserializeOwned>(&self, resp: reqwest::Response) -> Result<T, ApiError> {
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Err(ApiError::NotFound);
        }
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(ApiError::Http {
                status,
                message: body,
            });
        }
        serde_json::from_str(&body).map_err(|e| ApiError::Http {
            status,
            message: format!("JSON decode failed: {e} — raw body: {body}"),
        })
    }
}

/// Extract `filename="…"` from a Content-Disposition header value.
fn parse_disposition_filename(value: &str) -> Option<String> {
    let idx = value.find("filename=")?;
    let raw = &value[idx + "filename=".len()..];
    let raw = raw.split(';').next().unwrap_or(raw).trim();
    Some(raw.trim_matches('"').to_string()).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::parse_disposition_filename;

    #[test]
    fn parses_quoted_disposition_filename() {
        assert_eq!(
            parse_disposition_filename("attachment; filename=\"My Note.pdf\""),
            Some("My Note.pdf".to_string())
        );
    }

    #[test]
    fn parses_unquoted_disposition_filename() {
        assert_eq!(
            parse_disposition_filename("attachment; filename=note.docx"),
            Some("note.docx".to_string())
        );
    }

    #[test]
    fn missing_filename_yields_none() {
        assert_eq!(parse_disposition_filename("inline"), None);
    }
}
