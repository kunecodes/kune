use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::json;

use protocol::DeviceId;

use crate::{AccountError, DeviceInfo};

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_IMAGE: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRef {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TokenResponse {
    pub access_token: String,
    pub expires_in: u64,
    pub refresh_token: String,
    pub user: User,
    pub device: DeviceRef,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
    error_description: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Api {
    base: Arc<str>,
    agent: ureq::Agent,
}

impl Api {
    // ring is deprecated for its lack of post-quantum key exchange; aws-lc-rs needs CMake and
    // NASM to build on Windows. Same trade-off as the host's release check.
    #[allow(deprecated)]
    pub fn new(base: &str) -> Self {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .http_status_as_error(false)
            .tls_config(tls)
            .build()
            .into();
        Self {
            base: base.trim_end_matches('/').into(),
            agent,
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn sign_in_url(&self, challenge: &str, redirect_uri: &str, state: &str) -> String {
        format!(
            "{}/auth/desktop?code_challenge={challenge}&code_challenge_method=S256&redirect_uri={}&state={state}",
            self.base,
            encode_component(redirect_uri),
        )
    }

    pub fn exchange_code(
        &self,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
        device: &DeviceInfo,
    ) -> Result<TokenResponse, AccountError> {
        let body = json!({
            "grant_type": "authorization_code",
            "code": code,
            "code_verifier": verifier,
            "redirect_uri": redirect_uri,
            "device": {
                "id": device.id.to_string(),
                "name": device.name,
                "public_key": device.public_key.to_string(),
                "platform": std::env::consts::OS,
                "version": device.version,
            },
        });
        self.post("/api/auth/token", &body, None).and_then(parse)
    }

    pub fn refresh(&self, refresh_token: &str) -> Result<TokenResponse, AccountError> {
        let body = json!({ "grant_type": "refresh_token", "refresh_token": refresh_token });
        self.post("/api/auth/token", &body, None).and_then(parse)
    }

    pub fn fetch_image(&self, url: &str) -> Result<(String, Vec<u8>), AccountError> {
        let network = |reason: String| AccountError::Network {
            server: url.to_owned(),
            reason,
        };
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|error| network(error.to_string()))?;
        if !response.status().is_success() {
            return Err(network(format!("HTTP {}", response.status().as_u16())));
        }
        let media_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_IMAGE)
            .read_to_vec()
            .map_err(|error| network(error.to_string()))?;
        Ok((media_type, bytes))
    }

    pub fn logout(&self, access_token: &str) -> Result<(), AccountError> {
        self.post("/api/auth/logout", &json!({}), Some(access_token))
            .map(drop)
    }

    pub fn delete_user(&self, access_token: &str) -> Result<(), AccountError> {
        let request = self
            .agent
            .delete(format!("{}/api/me", self.base))
            .header("Authorization", format!("Bearer {access_token}"));
        self.read(request.call()).map(drop)
    }

    // `{ name?, accepts_remote? }`; `accepts_remote` only for this device.
    pub fn update_device(
        &self,
        access_token: &str,
        id: DeviceId,
        body: &serde_json::Value,
    ) -> Result<(), AccountError> {
        let request = self
            .agent
            .patch(format!("{}/api/devices/{id}", self.base))
            .content_type("application/json")
            .header("Authorization", format!("Bearer {access_token}"));
        self.read(request.send(body.to_string())).map(drop)
    }

    pub fn remove_device(&self, access_token: &str, id: DeviceId) -> Result<(), AccountError> {
        let request = self
            .agent
            .delete(format!("{}/api/devices/{id}", self.base))
            .header("Authorization", format!("Bearer {access_token}"));
        self.read(request.call()).map(drop)
    }

    fn post(
        &self,
        path: &str,
        body: &serde_json::Value,
        bearer: Option<&str>,
    ) -> Result<String, AccountError> {
        let mut request = self
            .agent
            .post(format!("{}{path}", self.base))
            .content_type("application/json");
        if let Some(token) = bearer {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        self.read(request.send(body.to_string()))
    }

    fn read(
        &self,
        response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<String, AccountError> {
        let network = |reason: String| AccountError::Network {
            server: self.base.to_string(),
            reason,
        };
        let mut response = response.map_err(|error| network(error.to_string()))?;
        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|error| network(error.to_string()))?;
        match status {
            200..=299 => Ok(text),
            400..=499 => Err(rejected(status, &text)),
            _ => Err(network(format!("HTTP {status}"))),
        }
    }
}

fn rejected(status: u16, text: &str) -> AccountError {
    match serde_json::from_str::<ErrorBody>(text) {
        Ok(body) => AccountError::Rejected {
            message: body.error_description.unwrap_or_else(|| body.error.clone()),
            code: Some(body.error),
        },
        Err(_) => AccountError::Rejected {
            code: None,
            message: format!("HTTP {status}"),
        },
    }
}

fn parse(text: String) -> Result<TokenResponse, AccountError> {
    serde_json::from_str(&text).map_err(|error| AccountError::Protocol(error.to_string()))
}

fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_ended_session_signs_out() {
        let ended = rejected(
            401,
            r#"{"error":"invalid_grant","error_description":"The session has ended."}"#,
        );
        assert_eq!(ended.to_string(), "The session has ended.");
        assert!(ended.ends_session() && !ended.is_temporary());
        assert!(AccountError::SignedOut.ends_session());

        for other in [
            rejected(429, r#"{"error":"rate_limited"}"#),
            rejected(400, r#"{"error":"invalid_request"}"#),
            rejected(401, "<html>Sign in to this Wi-Fi</html>"),
            rejected(429, ""),
            AccountError::Protocol("not JSON".into()),
            AccountError::Network {
                server: "server".into(),
                reason: "HTTP 503".into(),
            },
        ] {
            assert!(!other.ends_session() && other.is_temporary(), "{other:?}");
        }
    }
}
