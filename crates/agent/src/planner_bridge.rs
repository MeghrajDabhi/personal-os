use personalos_common::{Error, Result, Risk};

use crate::client::{complete, ChatRequest};
use crate::credentials::SecretString;
use crate::provider::ProviderConfig;

/// The system prompt used for the change planner. It intentionally describes the
/// *only* thing the model is allowed to produce: a JSON change plan. The model
/// never sees a shell, and the plan is re-validated locally (`plan_from_json`)
/// before anything happens.
pub const SYSTEM_PROMPT: &str = r#"You are the Personal OS change planner.

You convert a user's natural-language request into a JSON change plan for a
Linux operating system. You do not execute anything yourself.

Reply with JSON only, no prose and no markdown fences, using exactly this shape:

{
  "intent": "<the user's request in one sentence>",
  "summary": "<what will change, one line>",
  "risk": "level1_instant" | "level2_reload" | "level3_extension",
  "changes": [
    { "kind": "write_file", "path": "<relative path>", "content": "<full file content>" },
    { "kind": "create_directory", "path": "<relative path>" }
  ],
  "notes": ["<optional note>"]
}

Rules:
- Paths are relative to the system root, without leading slash, and must never
  contain "..".
- Configuration changes belong under etc/personalos/.
- Level 1 covers themes, icons, keybindings and user preferences.
- Level 2 covers service reloads; describe them in "notes" instead of guessing
  service internals.
- Never propose destructive operations, disk formatting, kernel changes or
  anything that would require a reboot. If the request needs that, reply with
  {"error": "requires an explicit user operation"} instead of a plan.
- Keep changes small and reversible. Do not invent files that already exist
  elsewhere in the system.
"#;

pub fn evolution_prompt(user_request: &str) -> ChatRequest {
    ChatRequest {
        system: SYSTEM_PROMPT.to_string(),
        user: user_request.to_string(),
        max_tokens: 2048,
        temperature: 0.2,
    }
}

/// Ask the configured provider for a plan and return the JSON text.
/// Validation happens in `personalos_evolve::plan_from_json`, not here.
pub fn propose_plan(
    cfg: &ProviderConfig,
    key: &SecretString,
    user_request: &str,
) -> Result<String> {
    if user_request.trim().is_empty() {
        return Err(Error::Invalid("request is empty".into()));
    }
    if user_request.len() > 4000 {
        return Err(Error::Invalid("request is too long (max 4000 characters)".into()));
    }
    let text = complete(cfg, key, &evolution_prompt(user_request))?;
    Ok(extract_json(&text))
}

/// Models sometimes wrap JSON in markdown fences or add a sentence. Extract the
/// outermost JSON object so validation can give a precise error.
pub fn extract_json(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(start) = trimmed.find('{') {
        if let Some(end) = trimmed.rfind('}') {
            if end > start {
                return trimmed[start..=end].to_string();
            }
        }
    }
    trimmed.to_string()
}

/// The risk levels the planner may emit.
pub fn planner_allowed_risks() -> &'static [Risk] {
    &[Risk::Level1Instant, Risk::Level2Reload, Risk::Level3Extension]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_json_from_markdown_fence() {
        let text = "Here is the plan:\n```json\n{\"intent\":\"x\",\"changes\":[]}\n```\n";
        assert_eq!(extract_json(text), "{\"intent\":\"x\",\"changes\":[]}");
    }

    #[test]
    fn prompt_never_mentions_dangerous_plans() {
        assert!(SYSTEM_PROMPT.contains("Never propose destructive operations"));
        assert!(!planner_allowed_risks().contains(&Risk::Dangerous));
    }

    #[test]
    fn rejects_empty_requests() {
        let cfg = ProviderConfig {
            id: "x".into(),
            name: "X".into(),
            kind: crate::provider::ProviderKind::OpenAiCompatible,
            endpoint: "https://example.com/v1".into(),
            model: "m".into(),
        };
        let key = SecretString::new("k");
        assert!(propose_plan(&cfg, &key, "   ").is_err());
    }
}
