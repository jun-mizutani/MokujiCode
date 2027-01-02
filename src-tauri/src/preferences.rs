// MokujiCode
// Copyright (C) 2026-2027 Jun Mizutani
// 画面設定とプロジェクト一覧をアプリデータに分けて保存する

use crate::agent_changes::write_atomic;
use serde_json::{Map, Value};
use std::{fs, io::ErrorKind, path::Path, sync::Mutex};
use tauri::Manager;

type Settings = Map<String, Value>;
const PROJECT_FIELDS: &[&str] = &[
    "agentProjects",
    "agentProjectNames",
    "agentGitSelections",
    "lastAgentProject",
    "lastAgentSession",
];
static LOCK: Mutex<()> = Mutex::new(());

fn read(path: &Path) -> Result<Option<Settings>, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<Settings>(&bytes)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

// 初回だけ不足分を旧設定で補う。中断後の再起動でも作成済みのファイルを優先する
fn access(
    dir: &Path,
    input: Option<Settings>,
    initialize: bool,
) -> Result<Option<Settings>, String> {
    let _guard = LOCK.lock().map_err(|e| e.to_string())?;
    let mut merged = Settings::new();
    let mut pending = Vec::new();
    for (file, project) in [("preferences.json", false), ("projects.json", true)] {
        let path = dir.join(file);
        let old = read(&path)?;
        if input.is_none() && old.is_none() {
            return Ok(None);
        }
        let source = if initialize && old.is_some() {
            old.as_ref()
        } else {
            input.as_ref()
        }
        .ok_or("Missing preferences")?;
        let fields: Settings = source
            .iter()
            .filter(|(key, _)| PROJECT_FIELDS.contains(&key.as_str()) == project)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !(initialize && old.is_some()) && old.as_ref() != Some(&fields) {
            pending.push((
                path,
                serde_json::to_vec_pretty(&fields).map_err(|e| e.to_string())?,
                old.is_some(),
            ));
        }
        merged.extend(fields);
    }
    for (path, bytes, overwrite) in pending {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        write_atomic(&path, &bytes, overwrite, None, || Ok(()))?;
    }
    Ok(Some(merged))
}

#[tauri::command]
pub fn load_preferences(
    app: tauri::AppHandle,
    legacy: Option<Settings>,
) -> Result<Option<Settings>, String> {
    access(
        &app.path().app_data_dir().map_err(|e| e.to_string())?,
        legacy,
        true,
    )
}

#[tauri::command]
pub fn save_preferences(app: tauri::AppHandle, settings: Settings) -> Result<(), String> {
    access(
        &app.path().app_data_dir().map_err(|e| e.to_string())?,
        Some(settings),
        false,
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn migrate_and_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let data = json!({"agentProjects":["/work","mokuji:id:/work"],"agentProjectNames":{"mokuji:id:/work":"レビュー"},
            "lastAgentProject":"mokuji:id:/work","lastAgentSession":3,"agentGitSelections":{"/work":"app"},
            "favoriteDirectories":["/work"],"keybindings":{"save":"cmd+s"},"uiLanguage":"en"});
        let legacy = data.as_object().unwrap().clone();
        assert!(access(dir, None, true).unwrap().is_none());
        assert_eq!(
            access(dir, Some(legacy.clone()), true).unwrap(),
            Some(legacy.clone())
        );
        assert_eq!(read(&dir.join("projects.json")).unwrap().unwrap().len(), 5);
        assert_eq!(
            read(&dir.join("preferences.json")).unwrap().unwrap().len(),
            3
        );
        let mut next = legacy.clone();
        next.insert("lastAgentSession".into(), json!(7));
        access(dir, Some(next.clone()), false).unwrap();
        assert_eq!(access(dir, None, true).unwrap(), Some(next.clone()));
        fs::remove_file(dir.join("preferences.json")).unwrap();
        assert_eq!(access(dir, Some(legacy), true).unwrap(), Some(next.clone()));
        fs::write(dir.join("projects.json"), "{").unwrap();
        assert!(access(dir, Some(next), false).is_err());
        assert_eq!(fs::read_to_string(dir.join("projects.json")).unwrap(), "{");
    }
}
