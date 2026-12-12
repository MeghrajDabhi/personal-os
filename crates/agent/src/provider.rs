use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use personalos_common::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// `/v1/chat/completions` with `Authorization: Bearer`.
    OpenAiCompatible,
    /// `/v1/messages` with `x-api-key` and `anthropic-version`.
    Anthropic,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::OpenAiCompatible => "openai_compatible",
            ProviderKind::Anthropic => "anthropic",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    /// Base URL, e.g. https://api.example.com/v1
    pub endpoint: String,
    pub model: String,
}

impl ProviderConfig {
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            problems.push(
                "id must contain only lower-case letters, digits, '-' and '_'".to_string(),
            );
        }
        if self.model.trim().is_empty() {
            problems.push("model must not be empty".into());
        }
        let endpoint = self.endpoint.trim();
        let is_https = endpoint.starts_with("https://");
        let is_local_http = endpoint.starts_with("http://127.0.0.1")
            || endpoint.starts_with("http://localhost");
        if !is_https && !is_local_http {
            problems.push(
                "endpoint must use https:// (http:// is only accepted for localhost)".into(),
            );
        }
        problems
    }
}

/// Non-secret configuration stored in `/etc/personalos/ai/providers.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default)]
    pub active: Option<String>,
    #[serde(default)]
    pub providers: Vec<ProviderConfig>,
}

impl AiConfig {
    pub fn path(root: &std::path::Path) -> PathBuf {
        root.join("etc/personalos/ai/providers.json")
    }

    pub fn load(root: &std::path::Path) -> Result<AiConfig> {
        match std::fs::read(Self::path(root)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(AiConfig::default()),
            Err(e) => Err(Error::Io(e)),
        }
    }

    pub fn save(&self, root: &std::path::Path) -> Result<()> {
        let path = Self::path(root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn add(&mut self, provider: ProviderConfig) -> Result<()> {
        let problems = provider.validate();
        if !problems.is_empty() {
            return Err(Error::Invalid(problems.join("; ")));
        }
        self.providers.retain(|p| p.id != provider.id);
        if self.active.is_none() {
            self.active = Some(provider.id.clone());
        }
        self.providers.push(provider);
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<ProviderConfig> {
        let index = self
            .providers
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| Error::NotFound(format!("provider '{id}'")))?;
        let removed = self.providers.remove(index);
        if self.active.as_deref() == Some(id) {
            self.active = self.providers.first().map(|p| p.id.clone());
        }
        Ok(removed)
    }

    pub fn active_provider(&self) -> Result<&ProviderConfig> {
        let id = self
            .active
            .as_deref()
            .ok_or_else(|| Error::Invalid("no AI provider is configured".into()))?;
        self.providers
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| Error::NotFound(format!("active provider '{id}'")))
    }

    pub fn get(&self, id: &str) -> Result<&ProviderConfig> {
        self.providers
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| Error::NotFound(format!("provider '{id}'")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(endpoint: &str) -> ProviderConfig {
        ProviderConfig {
            id: "demo".into(),
            name: "Demo".into(),
            kind: ProviderKind::OpenAiCompatible,
            endpoint: endpoint.into(),
            model: "demo-model".into(),
        }
    }

    #[test]
    fn requires_https_except_localhost() {
        assert!(provider("https://api.example.com/v1").validate().is_empty());
        assert!(provider("http://localhost:8080/v1").validate().is_empty());
        assert!(!provider("http://api.example.com/v1").validate().is_empty());
        assert!(!provider("ftp://example.com").validate().is_empty());
    }

    #[test]
    fn config_round_trips_without_secrets() {
        let root = std::env::temp_dir().join(format!("pos-aicfg-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut config = AiConfig::default();
        config.add(provider("https://api.example.com/v1")).unwrap();
        config.save(&root).unwrap();

        let text = std::fs::read_to_string(AiConfig::path(&root)).unwrap();
        assert!(!text.to_lowercase().contains("api_key"));
        assert!(!text.contains("sk-"));

        let loaded = AiConfig::load(&root).unwrap();
        assert_eq!(loaded.active_provider().unwrap().id, "demo");
    }
}
