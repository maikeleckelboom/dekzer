//! Headless analysis commands against a registered profile.

use analysis_core::Coordinator;
use anyhow::Result;
use library_core::testing::{
    analysis::fixture,
    rusqlite::{self, Connection},
};
use std::fs;

#[test]
fn headless_commands_submit_drain_and_observe_the_active_profile() -> Result<()> {
    let f = fixture(2)?;
    let invoke = |command: &str| -> Result<Vec<serde_json::Value>> {
        let args = command
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut bytes = Vec::new();
        crate::analysis::cli::execute(&f.profile, &args, &mut bytes)?;
        String::from_utf8(bytes)?
            .lines()
            .map(|line| Ok(serde_json::from_str(line)?))
            .collect()
    };
    let command = format!(
        "submit inspect center-residual region {} 10 100",
        f.tracks[0]
    );
    let submitted = invoke(&command)?;
    assert_eq!(submitted.len(), 2);
    let id = submitted[0]["id"].as_i64().unwrap();
    assert_eq!(submitted[1]["sealed"], true);
    assert_eq!(invoke(&command)?[0]["id"], id);
    let executor = Coordinator::open(&f.profile, Default::default())?;
    assert_eq!(
        invoke(&format!("status {id}"))?[0]["request"]["token"],
        "inspect"
    );
    assert_eq!(
        invoke(&format!("activity {id}"))?[0][0]["track"],
        f.tracks[0]
    );
    assert_eq!(invoke("list")?[0][0]["id"], id);
    assert!(invoke(&format!("pause {id}")).is_err());
    drop(executor);
    let drained = invoke(&format!("run {id}"))?;
    assert_eq!(drained[0]["fulfilled"], 1, "{drained:?}");
    assert!(invoke("submit invalid center-residual region 1 4 4").is_err());
    Ok(())
}

#[test]
fn incompatible_catalog_preserves_profile_on_headless_submit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join(library_core::schema::FILE_NAME);
    let db = Connection::open(&path)?;
    db.execute_batch("PRAGMA user_version=1; CREATE TABLE marker(value TEXT)")?;
    drop(db);
    let before = fs::read(&path)?;
    let args = ["submit", "guard", "preview", "library"].map(str::to_owned);
    assert!(crate::analysis::cli::execute(dir.path(), &args, &mut Vec::new()).is_err());
    assert_eq!(fs::read(&path)?, before);
    assert!(!dir.path().join(analysis_core::schema::FILE_NAME).exists());
    Ok(())
}

#[test]
fn repeated_catalog_preparation_pins_verified_payloads_and_repairs_only_damage() -> Result<()> {
    let f = fixture(3)?;
    let invoke = |args: &[&str]| -> Result<serde_json::Value> {
        let args = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut bytes = Vec::new();
        crate::analysis::cli::execute(&f.profile, &args, &mut bytes)?;
        Ok(serde_json::from_str(
            std::str::from_utf8(&bytes)?.lines().next().unwrap(),
        )?)
    };
    let prepare = |token| -> Result<i64> {
        let id = invoke(&["submit", token, "all", "library"])?["id"]
            .as_i64()
            .unwrap();
        assert_eq!(invoke(&["run", &id.to_string()])?["fulfilled"], 6);
        Ok(id)
    };
    prepare("first")?;
    let db = Connection::open(f.profile.join(analysis_core::schema::FILE_NAME))?;
    let attempts = || -> rusqlite::Result<i64> {
        db.query_row("SELECT sum(attempt) FROM jobs", [], |r| r.get(0))
    };
    let original = attempts()?;
    let manifest = || -> rusqlite::Result<Vec<(i64, i64, Vec<u8>)>> {
        db.prepare("SELECT job,product,digest FROM artifacts ORDER BY job,product")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    };
    let evidence = manifest()?;
    let reused = prepare("again")?;
    assert_eq!(attempts()?, original);
    assert_eq!(
        db.query_row(
            "SELECT tracks FROM request_reuse WHERE request=?",
            [reused],
            |r| r.get::<_, i64>(0)
        )?,
        6
    );
    db.execute("UPDATE artifacts SET data=zeroblob(length(data)) WHERE id=(SELECT min(id) FROM artifacts WHERE product=2)",[])?;
    prepare("recover checksum")?;
    assert_eq!(attempts()?, original + 1);
    assert_eq!(manifest()?, evidence);
    Ok(())
}
