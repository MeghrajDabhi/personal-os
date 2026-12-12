//! End-to-end behaviour of the Evolution Engine, in the same order a real change
//! takes: plan -> snapshot -> apply -> verify -> (optional) rollback.

use personalos_evolve::transaction::safe_relative;
use personalos_evolve::{plan_from_json, Change, Store};
use personalos_evolve::transaction::HealthStatus;

fn temp_root(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "personalos-evolve-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn applies_a_change_and_keeps_a_snapshot() {
    let root = temp_root("apply");
    let store = Store::new(&root, root.join(".state"));
    let outcome = store
        .apply(
            "change theme",
            &[Change::WriteFile {
                path: "etc/personalos/theme.json".into(),
                content: r#"{"name":"silver"}"#.into(),
            }],
            |_root| Ok(()),
        )
        .unwrap();

    assert!(outcome.is_live());
    assert_eq!(outcome.health, HealthStatus::Healthy);
    let theme = std::fs::read_to_string(root.join("etc/personalos/theme.json")).unwrap();
    assert!(theme.contains("silver"));

    let snapshots = store.list_snapshots().unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].label, "change theme");

    // The journal is written and contains the successful record.
    let journal = std::fs::read_to_string(store.journal_path()).unwrap();
    assert!(journal.contains("\"health\":\"healthy\""));
}

#[test]
fn failed_health_check_rolls_back_automatically() {
    let root = temp_root("health");
    let store = Store::new(&root, root.join(".state"));

    store
        .apply(
            "install base",
            &[Change::WriteFile {
                path: "etc/personalos/theme.json".into(),
                content: r#"{"name":"dark"}"#.into(),
            }],
            |_| Ok(()),
        )
        .unwrap();

    // A later change that breaks the system must not overwrite the working file.
    let outcome = store
        .apply(
            "broken theme",
            &[Change::WriteFile {
                path: "etc/personalos/theme.json".into(),
                content: "not json".into(),
            }],
            |_| Err(personalos_common::Error::Invalid("theme did not load".into())),
        )
        .unwrap();

    assert!(!outcome.is_live());
    assert_eq!(outcome.health, HealthStatus::RolledBack);
    let theme = std::fs::read_to_string(root.join("etc/personalos/theme.json")).unwrap();
    assert_eq!(theme, r#"{"name":"dark"}"#, "previous state restored");
}

#[test]
fn rollback_removes_files_that_did_not_exist_before() {
    let root = temp_root("newfile");
    let store = Store::new(&root, root.join(".state"));
    let outcome = store
        .apply(
            "create launcher",
            &[Change::WriteFile {
                path: "etc/personalos/launchers/demo.desktop".into(),
                content: "[Desktop Entry]\nName=Demo\n".into(),
            }],
            |_| Err(personalos_common::Error::Invalid("launcher failed to parse".into())),
        )
        .unwrap();

    assert_eq!(outcome.health, HealthStatus::RolledBack);
    assert!(!root.join("etc/personalos/launchers/demo.desktop").exists());
}

#[test]
fn restore_reverts_a_committed_change() {
    let root = temp_root("restore");
    let store = Store::new(&root, root.join(".state"));

    store
        .apply(
            "v1",
            &[Change::WriteFile {
                path: "etc/personalos/config.json".into(),
                content: "{\"a\":1}".into(),
            }],
            |_| Ok(()),
        )
        .unwrap();
    let outcome = store
        .apply(
            "v2",
            &[Change::WriteFile {
                path: "etc/personalos/config.json".into(),
                content: "{\"a\":2}".into(),
            }],
            |_| Ok(()),
        )
        .unwrap();

    let restored = store.restore(&outcome.snapshot_id).unwrap();
    assert_eq!(restored, vec!["etc/personalos/config.json".to_string()]);
    let content = std::fs::read_to_string(root.join("etc/personalos/config.json")).unwrap();
    assert_eq!(content, "{\"a\":1}");
}

#[test]
fn invalid_plan_from_a_model_is_rejected() {
    let bad = r#"{
        "intent": "escape",
        "summary": "escape",
        "risk": "level1_instant",
        "changes": [{"kind": "write_file", "path": "../../etc/passwd", "content": "x"}]
    }"#;
    assert!(plan_from_json(bad).is_err());

    let dangerous = r#"{
        "intent": "wipe",
        "summary": "wipe",
        "risk": "dangerous",
        "changes": [{"kind": "remove_file", "path": "etc/personalos"}]
    }"#;
    assert!(plan_from_json(dangerous).is_err());

    let good = r#"{
        "intent": "change theme",
        "summary": "change theme to silver",
        "risk": "level1_instant",
        "changes": [{"kind": "write_file", "path": "etc/personalos/theme.json", "content": "{}"}]
    }"#;
    assert!(plan_from_json(good).is_ok());
}

#[test]
fn apply_rejects_empty_change_sets() {
    let root = temp_root("empty");
    let store = Store::new(&root, root.join(".state"));
    assert!(store.apply("nothing", &[], |_| Ok(())).is_err());
}

#[test]
fn path_validation_is_shared_with_the_planner() {
    assert!(safe_relative("etc/personalos/theme.json").is_ok());
    assert!(safe_relative("/etc/personalos/theme.json").is_err());
}
