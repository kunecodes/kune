use std::time::Duration;

use protocol::ModelInfo;
use serde::Deserialize;
use serde_json::{Value, json};

use super::endpoint::{Model, Served};
use crate::harness::{HarnessError, cli::http_agent};

const TIMEOUT: Duration = Duration::from_secs(5);
// A big model takes minutes to come off a slow disk.
const LOAD_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const PORT: &str = "11434";

#[derive(Deserialize)]
struct Tags {
    models: Vec<Tag>,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    details: Details,
    // Older versions leave it out.
    capabilities: Option<Vec<String>>,
    // Set on a model that runs in Ollama's cloud.
    #[serde(default)]
    remote_host: String,
}

#[derive(Default, Deserialize)]
struct Details {
    #[serde(default)]
    parameter_size: String,
    context_length: Option<u64>,
}

#[derive(Deserialize)]
struct Running {
    models: Vec<Loaded>,
}

#[derive(Deserialize)]
struct Loaded {
    name: String,
    context_length: Option<u64>,
}

// `OLLAMA_HOST` as Ollama reads it: any of a scheme, a host and a port. It may be the address the
// server listens on, and `0.0.0.0` can't be connected to.
pub(super) fn url(host: Option<&str>) -> String {
    let host = host.unwrap_or_default().trim().trim_end_matches('/');
    let (scheme, rest, port) = match host.split_once("://") {
        Some(("https", rest)) => ("https", rest, "443"),
        Some((_, rest)) => ("http", rest, "80"),
        None => ("http", host, PORT),
    };
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, String::new()),
    };
    // An IPv6 address has colons of its own.
    let (name, port) = match authority.rsplit_once(':') {
        Some((name, port)) if !name.contains(':') || name.ends_with(']') => (name, port),
        _ => (authority, port),
    };
    let name = match name {
        "" | "0.0.0.0" => "127.0.0.1",
        "::" | "[::]" => "[::1]",
        name => name,
    };
    match name.contains(':') && !name.starts_with('[') {
        true => format!("{scheme}://[{name}]:{port}{path}"),
        false => format!("{scheme}://{name}:{port}{path}"),
    }
}

pub(super) async fn served(url: String) -> Result<Served, HarnessError> {
    blocking(move || {
        let tags: Tags = parse(ask(&url, "/api/tags", None, TIMEOUT)?)?;
        let version = ask(&url, "/api/version", None, TIMEOUT).ok();
        Ok(Served {
            version: version.and_then(|v| Some(v["version"].as_str()?.to_owned())),
            models: tags.models.into_iter().filter_map(model).collect(),
        })
    })
    .await
}

// The context can't be asked for in a request on Anthropic's API: a model is loaded with what the
// server is set to, and only says how much that is once it's loaded.
pub(super) async fn load(url: String, model: String) -> Result<Option<u64>, HarnessError> {
    blocking(move || {
        let body = json!({ "model": model, "stream": false });
        ask(&url, "/api/generate", Some(body), LOAD_TIMEOUT)?;
        let running: Running = parse(ask(&url, "/api/ps", None, TIMEOUT)?)?;
        Ok((running.models.into_iter())
            .find(|loaded| loaded.name == model)
            .and_then(|loaded| loaded.context_length))
    })
    .await
}

// `None` for one that can't use tools, like an embedding model.
fn model(tag: Tag) -> Option<Model> {
    if (tag.capabilities.as_ref()).is_some_and(|all| !all.iter().any(|one| one == "tools")) {
        return None;
    }
    let cloud = !tag.remote_host.is_empty();
    let size = match cloud {
        true => "Runs in Ollama's cloud".to_owned(),
        false => format!("{:.1} GB", tag.size as f64 / 1e9),
    };
    let description = match tag.details.parameter_size.as_str() {
        "" => size,
        parameters => format!("{parameters} parameters, {size}"),
    };
    Some(Model {
        info: ModelInfo {
            label: tag.name.trim_end_matches(":latest").to_owned(),
            id: tag.name,
            description: Some(description),
            efforts: Vec::new(),
            fast_mode: false,
            default_effort: None,
        },
        context: tag.details.context_length.filter(|_| cloud),
    })
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, HarnessError> + Send + 'static,
) -> Result<T, HarnessError> {
    (tokio::task::spawn_blocking(work).await)
        .map_err(|_| HarnessError::Failed("The host is stopping.".into()))?
}

fn ask(
    url: &str,
    path: &str,
    body: Option<Value>,
    timeout: Duration,
) -> Result<Value, HarnessError> {
    let agent = http_agent(timeout);
    let url = format!("{url}{path}");
    let sent = match body {
        Some(body) => (agent.post(&url))
            .header("Content-Type", "application/json")
            .send(body.to_string()),
        None => agent.get(&url).call(),
    };
    let mut response = sent.map_err(|error| match error {
        ureq::Error::Timeout(_) => failed("Ollama didn't answer in time."),
        error => {
            tracing::debug!(%error, url, "couldn't reach Ollama");
            failed("Ollama isn't running.")
        }
    })?;
    let status = response.status();
    let text = (response.body_mut().read_to_string()).map_err(|error| failed(error.to_string()))?;
    let answer: Value = serde_json::from_str(&text).unwrap_or_default();
    if status.is_success() {
        return Ok(answer);
    }
    Err(failed(match answer["error"].as_str() {
        Some(error) => format!("Ollama: {error}"),
        None => format!("Ollama answered with {status}."),
    }))
}

fn parse<T: for<'de> Deserialize<'de>>(answer: Value) -> Result<T, HarnessError> {
    serde_json::from_value(answer)
        .map_err(|error| failed(format!("Couldn't read Ollama's answer: {error}")))
}

fn failed(message: impl Into<String>) -> HarnessError {
    HarnessError::Failed(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_host_as_ollama_does() {
        for (host, expected) in [
            (None, "http://127.0.0.1:11434"),
            (Some(""), "http://127.0.0.1:11434"),
            (Some("0.0.0.0"), "http://127.0.0.1:11434"),
            (Some(":8080"), "http://127.0.0.1:8080"),
            (Some("box.local"), "http://box.local:11434"),
            (Some("http://box.local"), "http://box.local:80"),
            (
                Some("https://box.local/ollama/"),
                "https://box.local:443/ollama",
            ),
            (Some("::1"), "http://[::1]:11434"),
            (Some("[::]:9000"), "http://[::1]:9000"),
        ] {
            assert_eq!(url(host), expected, "{host:?}");
        }
    }

    #[test]
    fn lists_only_models_that_use_tools() {
        let tags: Tags = parse(json!({ "models": [
            { "name": "qwen:latest", "size": 6_550_811_033_u64, "capabilities": ["completion", "tools"],
              "details": { "parameter_size": "9.0B", "context_length": 262_144 } },
            { "name": "embed:latest", "capabilities": ["embedding"] },
            { "name": "big:cloud", "capabilities": ["tools"], "remote_host": "https://ollama.com:443",
              "details": { "context_length": 262_144 } },
            { "name": "old:7b" },
        ]}))
        .unwrap();
        let models: Vec<Model> = tags.models.into_iter().filter_map(model).collect();
        let shown: Vec<_> = (models.iter())
            .map(|m| (m.info.id.as_str(), m.info.label.as_str(), m.context))
            .collect();
        assert_eq!(
            shown,
            [
                ("qwen:latest", "qwen", None),
                ("big:cloud", "big:cloud", Some(262_144)),
                ("old:7b", "old:7b", None),
            ]
        );
        assert_eq!(
            models[0].info.description.as_deref(),
            Some("9.0B parameters, 6.6 GB")
        );
    }
}
