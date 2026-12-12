//! Turning a user request into a validated change plan.
//!
//! `RulePlanner` is a deterministic planner for the small set of Level-1 changes
//! Personal OS supports natively. `plan_from_json` is the boundary used for
//! model-generated plans: whatever the AI returns must pass through this
//! validator, and a plan can never carry `Dangerous` risk - those actions exist
//! only as explicit, individually confirmed control operations.

use serde::{Deserialize, Serialize};

use personalos_common::{Error, Result, Risk};

use crate::transaction::{safe_relative, Change, Store};

pub const MAX_CHANGES_PER_PLAN: usize = 50;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// What the user asked for, in their own words.
    pub intent: String,
    /// One-line description shown in the approval prompt.
    pub summary: String,
    pub risk: Risk,
    pub changes: Vec<Change>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidationReport {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl ValidationReport {
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Parse and validate a model-generated plan.
pub fn plan_from_json(json: &str) -> Result<Plan> {
    let plan: Plan = serde_json::from_str(json)
        .map_err(|e| Error::Invalid(format!("plan is not valid JSON: {e}")))?;
    validate_plan(&plan)?;
    Ok(plan)
}

pub fn validate_plan(plan: &Plan) -> Result<()> {
    if plan.changes.is_empty() {
        return Err(Error::Invalid("plan contains no changes".into()));
    }
    if plan.changes.len() > MAX_CHANGES_PER_PLAN {
        return Err(Error::Invalid(format!(
            "plan touches {} files; the limit is {MAX_CHANGES_PER_PLAN}",
            plan.changes.len()
        )));
    }
    if plan.intent.trim().is_empty() {
        return Err(Error::Invalid("plan has no intent".into()));
    }
    if matches!(plan.risk, Risk::Dangerous | Risk::Level4Restart) {
        return Err(Error::Denied(
            "AI-generated plans may only request Level 1-3 changes; a reboot or destructive action must be an explicit, confirmed control operation".into(),
        ));
    }
    for change in &plan.changes {
        safe_relative(change.path())
            .map_err(|e| Error::Invalid(format!("invalid path in plan: {e}")))?;
    }
    Ok(())
}

/// Deterministic planner for natively supported Level-1 requests.
pub struct RulePlanner;

impl RulePlanner {
    /// Returns `None` when the request is not one of the natively understood
    /// intents; the caller should then ask a configured AI provider.
    pub fn plan(&self, store: &Store, request: &str) -> Option<Plan> {
        let normalized = normalize(request);

        if normalized.contains("theme") || normalized.contains("icon") {
            if let Some(name) = extract_value(&normalized, "theme") {
                let content = serde_json::json!({
                    "name": name,
                    "source": "evolution-engine",
                })
                .to_string();
                return Some(Plan {
                    intent: request.trim().to_string(),
                    summary: format!("change the interface theme to \"{name}\""),
                    risk: Risk::Level1Instant,
                    changes: vec![Change::WriteFile {
                        path: "etc/personalos/theme.json".into(),
                        content,
                    }],
                    notes: vec!["theme.json is watched by the shell; no restart is required".into()],
                });
            }
        }

        if normalized.contains("bind ") || normalized.contains("shortcut") {
            if let (Some(shortcut), Some(action)) = (
                extract_value(&normalized, "bind ").or_else(|| extract_value(&normalized, "shortcut")),
                extract_after(&normalized, " to "),
            ) {
                let mut bindings = read_bindings(store);
                bindings.insert(normalize_combo(&shortcut), serde_json::Value::String(action.clone()));
                let content = serde_json::to_string_pretty(&bindings).ok()?;
                return Some(Plan {
                    intent: request.trim().to_string(),
                    summary: format!("bind {} to {}", normalize_combo(&shortcut), action),
                    risk: Risk::Level1Instant,
                    changes: vec![Change::WriteFile {
                        path: "etc/personalos/keybindings.json".into(),
                        content,
                    }],
                    notes: vec!["keybindings are re-read by the shell through inotify".into()],
                });
            }
        }

        None
    }
}

fn read_bindings(store: &Store) -> serde_json::Map<String, serde_json::Value> {
    store
        .read("etc/personalos/keybindings.json")
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn normalize(s: &str) -> String {
    s.to_ascii_lowercase().trim().to_string()
}

/// "alt + e" -> "Alt+E"
pub fn normalize_combo(combo: &str) -> String {
    combo
        .split('+')
        .map(|part| {
            let p = part.trim();
            let mut chars = p.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("+")
}

fn extract_after(haystack: &str, marker: &str) -> Option<String> {
    let idx = haystack.find(marker)?;
    let raw = haystack[idx + marker.len()..].trim();
    clean_value(raw)
}

fn extract_value(haystack: &str, marker: &str) -> Option<String> {
    // Prefer the part after "to" ("change theme to silver").
    if let Some(after) = extract_after(haystack, " to ") {
        return Some(after);
    }
    extract_after(haystack, marker)
}

fn clean_value(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .trim_matches(|c: char| c == '"' || c == '\'' || c == '.' || c == '!' || c == ',' || c == ':')
        .trim()
        .to_string();
    if cleaned.is_empty() || cleaned.len() > 64 {
        None
    } else {
        Some(cleaned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_shortcuts() {
        assert_eq!(normalize_combo("alt + e"), "Alt+E");
        assert_eq!(normalize_combo("ctrl+shift+s"), "Ctrl+Shift+S");
    }

    #[test]
    fn rejects_dangerous_model_plans() {
        let plan = Plan {
            intent: "wipe".into(),
            summary: "wipe".into(),
            risk: Risk::Dangerous,
            changes: vec![Change::RemoveFile {
                path: "etc".into(),
            }],
            notes: vec![],
        };
        assert!(validate_plan(&plan).is_err());
    }

    #[test]
    fn rejects_path_traversal_in_model_plans() {
        let plan = Plan {
            intent: "escape".into(),
            summary: "escape".into(),
            risk: Risk::Level1Instant,
            changes: vec![Change::WriteFile {
                path: "../../etc/shadow".into(),
                content: "x".into(),
            }],
            notes: vec![],
        };
        assert!(validate_plan(&plan).is_err());
    }

    #[test]
    fn understands_theme_request() {
        let dir = std::env::temp_dir().join(format!("pos-plan-{}", std::process::id()));
        let store = Store::new(&dir, dir.join("state"));
        let plan = RulePlanner
            .plan(&store, "change all folder icons to silver")
            .expect("theme intent");
        assert_eq!(plan.risk, Risk::Level1Instant);
        assert!(plan.summary.contains("silver"));
    }

    #[test]
    fn understands_shortcut_request() {
        let dir = std::env::temp_dir().join(format!("pos-plan2-{}", std::process::id()));
        let store = Store::new(&dir, dir.join("state"));
        let plan = RulePlanner
            .plan(&store, "change my screenshot shortcut to alt + e")
            .expect("keybinding intent");
        assert_eq!(plan.changes.len(), 1);
        let content = match &plan.changes[0] {
            Change::WriteFile { content, .. } => content.clone(),
            _ => panic!("expected write"),
        };
        assert!(content.contains("Alt+E"), "{content}");
        assert_eq!(personalos_common::API_MAJOR, 1);
    }
}
