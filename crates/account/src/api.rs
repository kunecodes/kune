use std::{sync::Arc, time::Duration};

use protocol::{PublicKey, Timestamp};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;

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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub public_key: PublicKey,
    pub platform: String,
    pub version: String,
    pub created_at: Timestamp,
    pub last_seen_at: Timestamp,
    pub current: bool,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub accepting: bool,
}

#[derive(Deserialize)]
struct DeviceList {
    devices: Vec<Device>,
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
        self.post("/api/auth/token", &body, None)
            .and_then(|text| parse(&text))
    }

    pub fn refresh(&self, refresh_token: &str) -> Result<TokenResponse, AccountError> {
        let body = json!({ "grant_type": "refresh_token", "refresh_token": refresh_token });
        self.post("/api/auth/token", &body, None)
            .and_then(|text| parse(&text))
    }

    pub fn devices(&self, access_token: &str) -> Result<Vec<Device>, AccountError> {
        let text = self.send(Method::Get, "/api/devices", None, Some(access_token))?;
        parse::<DeviceList>(&text).map(|list| list.devices)
    }

    pub fn rename_device(
        &self,
        access_token: &str,
        id: &str,
        name: &str,
    ) -> Result<Device, AccountError> {
        let path = format!("/api/devices/{}", encode_component(id));
        let body = json!({ "name": name });
        let text = self.send(Method::Patch, &path, Some(&body), Some(access_token))?;
        parse(&text)
    }

    pub fn remove_device(&self, access_token: &str, id: &str) -> Result<(), AccountError> {
        let path = format!("/api/devices/{}", encode_component(id));
        self.send(Method::Delete, &path, None, Some(access_token))
            .map(drop)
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

    fn post(
        &self,
        path: &str,
        body: &serde_json::Value,
        bearer: Option<&str>,
    ) -> Result<String, AccountError> {
        self.send(Method::Post, path, Some(body), bearer)
    }

    fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
        bearer: Option<&str>,
    ) -> Result<String, AccountError> {
        let network = |reason: String| AccountError::Network {
            server: self.base.to_string(),
            reason,
        };
        let url = format!("{}{path}", self.base);
        let authorization = bearer.map(|token| format!("Bearer {token}"));
        let body = body.map(|body| body.to_string()).unwrap_or_default();
        let result = match method {
            Method::Get => authorize(self.agent.get(&url), &authorization).call(),
            Method::Delete => authorize(self.agent.delete(&url), &authorization).call(),
            Method::Post => authorize(self.agent.post(&url), &authorization)
                .content_type("application/json")
                .send(body),
            Method::Patch => authorize(self.agent.patch(&url), &authorization)
                .content_type("application/json")
                .send(body),
        };
        let mut response = result.map_err(|error| network(error.to_string()))?;
        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|error| network(error.to_string()))?;
        match status {
            200..=299 => Ok(text),
            401 if bearer.is_some() => Err(AccountError::Unauthorized),
            400..=499 => Err(match serde_json::from_str::<ErrorBody>(&text) {
                Ok(body) => AccountError::Rejected(body.error_description.unwrap_or(body.error)),
                Err(_) => AccountError::Rejected(format!("HTTP {status}")),
            }),
            _ => Err(network(format!("HTTP {status}"))),
        }
    }
}

enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

fn authorize<B>(
    request: ureq::RequestBuilder<B>,
    authorization: &Option<String>,
) -> ureq::RequestBuilder<B> {
    match authorization {
        Some(value) => request.header("Authorization", value),
        None => request,
    }
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T, AccountError> {
    serde_json::from_str(text).map_err(|error| AccountError::Protocol(error.to_string()))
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
    fn sign_in_url_encodes_the_redirect() {
        let api = Api::new("http://localhost:8787/");
        assert_eq!(
            api.sign_in_url("ch", "http://127.0.0.1:5000/callback", "st"),
            "http://localhost:8787/auth/desktop?code_challenge=ch&code_challenge_method=S256\
             &redirect_uri=http%3A%2F%2F127.0.0.1%3A5000%2Fcallback&state=st"
        );
    }
}
