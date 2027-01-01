// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-10
// アプリ識別子変更後も旧アプリデータを保全し、新しい保存先へ移す

use std::{fs, path::Path};
use tauri::Manager;

const LEGACY_IDENTIFIER: &str = "org.mztn.MokujiTauri";

/// 旧アプリ識別子のデータを新しい識別子の場所へ、既存ファイルを上書きせずに移す
/// 新旧両方にデータがある場合は新しい保存先を優先し、旧側の競合ファイルを残す
pub fn migrate_legacy_app_data(app: &tauri::AppHandle) -> Result<(), String> {
    let current = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    let parent = current
        .parent()
        .ok_or("アプリデータの親フォルダーを特定できません")?;
    let legacy = parent.join(LEGACY_IDENTIFIER);
    if legacy == current {
        return Ok(());
    }
    let legacy_metadata = match fs::symlink_metadata(&legacy) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if legacy_metadata.file_type().is_symlink() || !legacy_metadata.is_dir() {
        return Err(format!(
            "旧アプリデータ保存先が通常のフォルダーではありません: {}",
            legacy.display()
        ));
    }

    match fs::symlink_metadata(&current) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::rename(&legacy, &current).map_err(|error| error.to_string())
        }
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            merge_missing_entries(&legacy, &current)
        }
        Ok(_) => Err(format!(
            "新しいアプリデータ保存先がフォルダーではありません: {}",
            current.display()
        )),
        Err(error) => Err(error.to_string()),
    }
}

/// 旧フォルダーから未登録の項目だけを移し、移せない重複項目は旧側に残す
fn merge_missing_entries(source: &Path, destination: &Path) -> Result<(), String> {
    for entry in fs::read_dir(source).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let source_type = entry.file_type().map_err(|error| error.to_string())?;
        match fs::symlink_metadata(&destination_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::rename(&source_path, &destination_path).map_err(|error| error.to_string())?;
            }
            Ok(destination_metadata)
                if source_type.is_dir()
                    && !source_type.is_symlink()
                    && destination_metadata.is_dir()
                    && !destination_metadata.file_type().is_symlink() =>
            {
                merge_missing_entries(&source_path, &destination_path)?;
            }
            Ok(_) => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    match fs::remove_dir(source) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
