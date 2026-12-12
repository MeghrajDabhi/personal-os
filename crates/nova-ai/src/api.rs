//! The NOVA AI app: a loopback HTTP API plus the static console UI.
//!
//! The browser is only a view. Every privileged decision happens here: the key
//! is stored in the root-only credential store, plans come from the model, and
//! application goes through `personalos-evolve`, which snapshots first and can
//! roll back.

use std::path::PathBuf;
use std::process::Command;

use personalos_agent::{
    complete, propose_plan, AiConfig, ChatRequest, CredentialStore, ProviderConfig, ProviderKind,
    SecretString,
};
use serde_json::{json, Value};

use crate::http::Request;

pub struct Config {
    pub root: PathBuf,
    pub state: PathBuf,
    pub ui: PathBuf,
    pub evolve: PathBuf,
    pub token: String,
}

pub struct Reply {
    pub code: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn json(code: u16, value: &Value) -> Reply {
        Reply {
            code,
            content_type: "application/json".into(),
            body: value.to_string().into_bytes(),
        }
    }

    pub fn error(code: u16, message: &str) -> Reply {
        Reply::json(code, &json!({ "ok": false, "error": message }))
    }

    pub fn text(code: u16, content_type: &str, body: String) -> Reply {
        Reply {
            code,
            content_type: content_type.into(),
            body: body.into_bytes(),
        }
    }
}

pub struct Server {
    pub config: Config,
}

impl Server {
    pub fn new(config: Config) -> Server {
        Server { config }
    }

    pub fn handle(&self, request: &Request) -> Reply {
        let path = request.path();
        if path.starts_with("/api/") {
            if !self.authorized(request) {
                return Reply::error(401, "missing or invalid console token");
            }
            return self.api(path, request);
        }
        self.static_file(path)
    }

    fn authorized(&self, request: &Request) -> bool {
        let provided = request
            .header("x-nova-token")
            .map(str::to_string)
            .or_else(|| request.query("token"));
        match provided {
            Some(token) => constant_time_eq(token.as_bytes(), self.config.token.as_bytes()),
            None => false,
        }
    }

    fn static_file(&self, path: &str) -> Reply {
        let name = match path {
            "/" | "/index.html" => "index.html",
            "/app.js" => "app.js",
            "/style.css" => "style.css",
            "/favicon.ico" => "favicon.ico",
            _ => return Reply::error(404, "not found"),
        };
        let file = self.config.ui.join(name);
        match std::fs::read(&file) {
            Ok(bytes) => Reply {
                code: 200,
                content_type: content_type(name).into(),
                body: bytes,
            },
            Err(_) => Reply::error(404, "console UI is not installed"),
        }
    }

    fn api(&self, path: &str, request: &Request) -> Reply {
        let result = match (path, request.method.as_str()) {
            ("/api/status", "GET") => self.status(),
            ("/api/provider", "POST") => self.set_provider(request),
            ("/api/chat", "POST") => self.chat(request),
            ("/api/propose", "POST") => self.propose(request),
            ("/api/apply", "POST") => self.apply(request),
            ("/api/snapshots", "GET") => self.snapshots(),
            ("/api/restore", "POST") => self.restore(request),
            (_, "GET") | (_, "POST") => Err((404, "unknown endpoint".to_string())),
            _ => Err((405, "method not allowed".to_string())),
        };
        match result {
            Ok(reply) => reply,
            Err((code, message)) => Reply::error(code, &message),
        }
    }

    fn status(&self) -> Result<Reply, (u16, String)> {
        let config = AiConfig::load(&self.config.root)
            .map_err(|e| (500, format!("read AI configuration: {e}")))?;
        let credentials = CredentialStore::new(self.config.root.clone());
        let providers: Vec<Value> = config
            .providers
            .iter()
            .map(|provider| {
                json!({
                    "id": provider.id,
                    "name": provider.name,
                    "kind": provider.kind.as_str(),
                    "endpoint": provider.endpoint,
                    "model": provider.model,
                    "has_key": credentials.contains(&provider.id),
                })
            })
            .collect();
        Ok(Reply::json(
            200,
            &json!({
                "ok": true,
                "version": env!("CARGO_PKG_VERSION"),
                "active": config.active,
                "providers": providers,
                "evolve": self.config.evolve.is_file(),
                "ui": self.config.ui.join("index.html").is_file(),
            }),
        ))
    }

    fn set_provider(&self, request: &Request) -> Result<Reply, (u16, String)> {
        let body = request.json().map_err(|e| (400, e))?;
        let kind = match body["kind"].as_str().unwrap_or("openai_compatible") {
            "anthropic" => ProviderKind::Anthropic,
            "openai_compatible" | "openai" => ProviderKind::OpenAiCompatible,
            other => return Err((400, format!("unknown provider kind '{other}'"))),
        };
        let provider = ProviderConfig {
            id: string_field(&body, "id")?,
            name: body["name"].as_str().unwrap_or("AI provider").to_string(),
            kind,
            endpoint: string_field(&body, "endpoint")?,
            model: string_field(&body, "model")?,
        };

        let mut config = AiConfig::load(&self.config.root)
            .map_err(|e| (500, format!("read AI configuration: {e}")))?;
        let id = provider.id.clone();
        config
            .add(provider)
            .map_err(|e| (400, e.to_string()))?;
        config.active = Some(id.clone());
        config
            .save(&self.config.root)
            .map_err(|e| (500, format!("save AI configuration: {e}")))?;

        if let Some(key) = body["key"].as_str() {
            if !key.trim().is_empty() {
                CredentialStore::new(self.config.root.clone())
                    .set(&id, key)
                    .map_err(|e| (500, format!("store key: {e}")))?;
            }
        }
        self.status()
    }

    fn chat(&self, request: &Request) -> Result<Reply, (u16, String)> {
        let body = request.json().map_err(|e| (400, e))?;
        let message = string_field(&body, "message")?;
        let (provider, key) = self.provider()?;
        let system = "You are NOVA's assistant, running inside a minimal Linux system whose \
                      desktop is created and changed on request. Be concise and concrete. When the \
                      user asks for a system change, say what you would change and why, and tell \
                      them to press Propose so the change is planned and approved.";
        let reply = complete(
            &provider,
            &key,
            &ChatRequest::new(system, message),
        )
        .map_err(|e| (502, e.to_string()))?;
        Ok(Reply::json(200, &json!({ "ok": true, "reply": reply })))
    }

    fn propose(&self, request: &Request) -> Result<Reply, (u16, String)> {
        let body = request.json().map_err(|e| (400, e))?;
        let text = string_field(&body, "request")?;
        let (provider, key) = self.provider()?;
        let raw = propose_plan(&provider, &key, &text).map_err(|e| (502, e.to_string()))?;
        let plan: Value = serde_json::from_str(&raw)
            .map_err(|e| (502, format!("the model did not return a valid plan: {e}")))?;
        Ok(Reply::json(200, &json!({ "ok": true, "plan": plan })))
    }

    fn apply(&self, request: &Request) -> Result<Reply, (u16, String)> {
        let body = request.json().map_err(|e| (400, e))?;
        let plan = body.get("plan").cloned().unwrap_or(body.clone());
        let plan_json = serde_json::to_string_pretty(&plan).map_err(|e| (400, e.to_string()))?;

        std::fs::create_dir_all(self.config.state.join("plans"))
            .map_err(|e| (500, format!("create state directory: {e}")))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let plan_path = self.config.state.join("plans").join(format!("plan-{stamp}.json"));
        std::fs::write(&plan_path, plan_json).map_err(|e| (500, format!("write plan: {e}")))?;

        let output = Command::new(&self.config.evolve)
            .arg("apply")
            .arg("--root")
            .arg(&self.config.root)
            .arg("--state")
            .arg(&self.config.state)
            .arg("--plan")
            .arg(&plan_path)
            .output()
            .map_err(|e| (500, format!("run the evolution engine: {e}")))?;

        let mut text = String::from_utf8_lossy(&output.stdout).to_string();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        if output.status.success() {
            Ok(Reply::json(
                200,
                &json!({ "ok": true, "output": text, "plan_file": plan_path }),
            ))
        } else {
            Ok(Reply::json(
                200,
                &json!({ "ok": false, "output": text, "plan_file": plan_path }),
            ))
        }
    }

    fn snapshots(&self) -> Result<Reply, (u16, String)> {
        let output = Command::new(&self.config.evolve)
            .arg("snapshots")
            .arg("--state")
            .arg(&self.config.state)
            .output()
            .map_err(|e| (500, format!("run the evolution engine: {e}")))?;
        let mut text = String::from_utf8_lossy(&output.stdout).to_string();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        Ok(Reply::json(200, &json!({ "ok": output.status.success(), "output": text })))
    }

    fn restore(&self, request: &Request) -> Result<Reply, (u16, String)> {
        let body = request.json().map_err(|e| (400, e))?;
        let id = string_field(&body, "id")?;
        let output = Command::new(&self.config.evolve)
            .arg("restore")
            .arg("--state")
            .arg(&self.config.state)
            .arg("--id")
            .arg(&id)
            .output()
            .map_err(|e| (500, format!("run the evolution engine: {e}")))?;
        let mut text = String::from_utf8_lossy(&output.stdout).to_string();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        Ok(Reply::json(
            200,
            &json!({ "ok": output.status.success(), "output": text, "snapshot": id }),
        ))
    }

    fn provider(&self) -> Result<(ProviderConfig, SecretString), (u16, String)> {
        let config = AiConfig::load(&self.config.root)
            .map_err(|e| (500, format!("read AI configuration: {e}")))?;
        let provider = config
            .active_provider()
            .map_err(|e| (400, format!("{e}; open Settings and save a provider first")))?
            .clone();
        let key = CredentialStore::new(self.config.root.clone())
            .get(&provider.id)
            .map_err(|e| (400, format!("{e}")))?;
        Ok((provider, key))
    }
}

fn string_field(body: &Value, name: &str) -> Result<String, (u16, String)> {
    match body[name].as_str() {
        Some(value) if !value.trim().is_empty() => Ok(value.trim().to_string()),
        _ => Err((400, format!("'{name}' is required"))),
    }
}

fn content_type(name: &str) -> &'static str {
    if name.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if name.ends_with(".js") {
        "text/javascript; charset=utf-8"
    } else if name.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if name.ends_with(".ico") {
        "image/x-icon"
    } else {
        "text/plain; charset=utf-8"
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left, right) in a.iter().zip(b.iter()) {
        difference |= left ^ right;
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::read_request;
    use std::io::Cursor;

    fn server(tag: &str) -> (Server, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "nova-ai-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let server = Server::new(Config {
            state: root.join("state"),
            ui: root.join("ui"),
            evolve: root.join("evolve"),
            token: "test-token".into(),
            root: root.clone(),
        });
        (server, root)
    }

    fn request(raw: &str) -> Request {
        let mut reader = Cursor::new(raw.as_bytes().to_vec());
        read_request(&mut reader).unwrap().unwrap()
    }

    #[test]
    fn api_requires_the_console_token() {
        let (server, _root) = server("token");
        let reply = server.handle(&request("GET /api/status HTTP/1.1\r\nHost: x\r\n\r\n"));
        assert_eq!(reply.code, 401);
    }

    #[test]
    fn status_reports_no_provider_initially() {
        let (server, _root) = server("status");
        let reply = server.handle(&request(
            "GET /api/status HTTP/1.1\r\nX-Nova-Token: test-token\r\n\r\n",
        ));
        assert_eq!(reply.code, 200);
        let value: Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["active"], Value::Null);
        assert_eq!(value["providers"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn saving_a_provider_stores_the_key_outside_the_config() {
        let (server, root) = server("provider");
        let body = r#"{"id":"demo","name":"Demo","kind":"openai_compatible","endpoint":"https://api.example.com/v1","model":"demo-model","key":"sk-secret-value"}"#;
        let raw = format!(
            "POST /api/provider HTTP/1.1\r\nX-Nova-Token: test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let reply = server.handle(&request(&raw));
        assert_eq!(reply.code, 200, "{}", String::from_utf8_lossy(&reply.body));

        let config = std::fs::read_to_string(root.join("etc/personalos/ai/providers.json")).unwrap();
        assert!(!config.contains("sk-secret-value"), "the key leaked into the config");
        assert!(config.contains("demo-model"));

        let key = std::fs::read_to_string(root.join("var/lib/personalos/secrets/ai/demo.key"));
        assert_eq!(key.unwrap().trim(), "sk-secret-value");
    }

    #[test]
    fn unknown_endpoints_and_traversal_are_refused() {
        let (server, _root) = server("routes");
        let missing = server.handle(&request(
            "GET /api/nope HTTP/1.1\r\nX-Nova-Token: test-token\r\n\r\n",
        ));
        assert_eq!(missing.code, 404);

        let traversal = server.handle(&request("GET /../../etc/passwd HTTP/1.1\r\n\r\n"));
        assert_eq!(traversal.code, 404);
    }

    #[test]
    fn chat_without_a_provider_explains_what_to_do() {
        let (server, _root) = server("chat");
        let body = r#"{"message":"hello"}"#;
        let raw = format!(
            "POST /api/chat HTTP/1.1\r\nX-Nova-Token: test-token\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let reply = server.handle(&request(&raw));
        assert_eq!(reply.code, 400);
        let value: Value = serde_json::from_slice(&reply.body).unwrap();
        assert!(value["error"].as_str().unwrap().contains("provider"));
    }
}