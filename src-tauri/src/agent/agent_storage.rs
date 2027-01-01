// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-11-30
// 対話・プロジェクトの退避、gzipアーカイブと復元を管理する

use super::{
    agent_history::{session_ids, session_path},
    agent_project::{project, project_location},
    AgentState, Running,
};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use serde::Serialize;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    sync::atomic::Ordering,
    time::UNIX_EPOCH,
};

/// プロジェクト設定、旧形式を含むセッションJSON、分割済みの往復記録を列挙する
pub(super) const PROJECT_SUFFIXES: &[&str] = &[
    "json",
    "turns",
    "receipts",
    "sessions",
    "limits.json",
    "development.json",
    "hooks.json",
    "verification.json",
    super::agent_references::SUFFIX,
    super::agent_git_repositories::SUFFIX,
    "session-one-deleted",
];

pub(super) fn archive_path(storage: &Path) -> PathBuf {
    storage.with_extension("tar.gz")
}

fn project_entries(storage: &Path) -> Vec<PathBuf> {
    PROJECT_SUFFIXES
        .iter()
        .map(|suffix| storage.with_extension(suffix))
        .collect()
}

/// データを持つ項目だけ選び、通常ファイルとディレクトリを確認する
fn existing(paths: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for path in paths {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() || metadata.is_dir() => found.push(path.clone()),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Unsupported storage entry",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}

/// 対象をアプリ内の退避先へまとめ、操作途中に失敗した場合は移動済み項目を戻す
fn relocate(
    paths: &[PathBuf],
    destination: &Path,
    finish: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let mut moved = Vec::new();
    let outcome = (|| {
        for source in existing(paths)? {
            let target = destination.join(source.file_name().ok_or(io::ErrorKind::InvalidInput)?);
            fs::rename(&source, &target)?;
            moved.push((source, target));
        }
        finish()
    })();
    if let Err(error) = outcome {
        for (source, target) in moved.into_iter().rev() {
            if let Err(rollback) = fs::rename(&target, &source) {
                return Err(io::Error::other(format!(
                    "{error}; rollback failed: {rollback}; {}",
                    destination.display()
                )));
            }
        }
        return Err(error);
    }
    Ok(())
}

/// 退避先を先に確保し、処理が中断しても移動済みのデータを残す
fn staging(parent: &Path, prefix: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(parent)?;
    Ok(tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(parent)?
        .into_path())
}

fn append_entry<W: io::Write>(
    archive: &mut tar::Builder<W>,
    path: &Path,
    name: &Path,
) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        archive.append_dir(name, path)?;
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            append_entry(archive, &entry.path(), &name.join(entry.file_name()))?;
        }
    } else if metadata.is_file() {
        archive.append_file(name, &mut fs::File::open(path)?)?;
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported archive entry",
        ));
    }
    Ok(())
}

/// アプリの保存項目だけを受け付け、gzipの末尾まで読んで検証する
fn read_archive(path: &Path, storage: &Path, destination: Option<&Path>) -> io::Result<()> {
    let mut archive = tar::Archive::new(GzDecoder::new(fs::File::open(path)?));
    let allowed = project_entries(storage);
    let mut seen = std::collections::HashSet::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.into_owned();
        let mut parts = name.components();
        let first = match parts.next() {
            Some(Component::Normal(first)) => first,
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        let kind = entry.header().entry_type();
        let Some(top) = allowed.iter().find(|path| path.file_name() == Some(first)) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let is_directory = top
            .extension()
            .is_some_and(|ext| ext == "turns" || ext == "sessions" || ext == "receipts");
        if parts
            .clone()
            .any(|part| !matches!(part, Component::Normal(_)))
            || (!kind.is_file() && !kind.is_dir())
            || (!is_directory && (parts.next().is_some() || !kind.is_file()))
            || !seen.insert(name)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Some(destination) = destination {
            if !entry.unpack_in(destination)? {
                return Err(io::ErrorKind::InvalidData.into());
            }
        } else {
            io::copy(&mut entry, &mut io::sink())?;
        }
    }
    io::copy(&mut archive.into_inner(), &mut io::sink())?;
    Ok(())
}

/// セッションの往復ファイルを含むアプリデータを一つのgzip tarへまとめ、展開済みの複製を整理する
fn archive_project(storage: &Path) -> io::Result<()> {
    let parent = storage.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let archive = archive_path(storage);
    let active = project_entries(storage);
    if !archive.try_exists()? {
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        let mut builder =
            tar::Builder::new(GzEncoder::new(temporary.as_file_mut(), Compression::best()));
        builder.follow_symlinks(false);
        for path in existing(&active)? {
            append_entry(
                &mut builder,
                &path,
                Path::new(path.file_name().ok_or(io::ErrorKind::InvalidInput)?),
            )?;
        }
        builder.into_inner()?.finish()?.sync_all()?;
        read_archive(temporary.path(), storage, None)?;
        temporary.persist_noclobber(&archive)?;
    } else {
        read_archive(&archive, storage, None)?;
    }
    // 圧縮版が正本になってから、元の展開済みデータを整理する
    let staged = staging(parent, ".archive-cleanup-")?;
    relocate(&active, &staged, || Ok(()))?;
    fs::remove_dir_all(staged)
}

fn restore_project(storage: &Path) -> io::Result<()> {
    let parent = storage.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let archive = archive_path(storage);
    let staged = tempfile::tempdir_in(parent)?;
    read_archive(&archive, storage, Some(staged.path()))?;
    let active = project_entries(storage);
    // 中断したアーカイブや復元で残った実体は、検証済みの圧縮版から置き換える
    let leftover = staging(parent, ".restore-cleanup-")?;
    relocate(&active, &leftover, || Ok(()))?;
    let restored: Vec<_> = active
        .iter()
        .map(|path| staged.path().join(path.file_name().unwrap()))
        .collect();
    if let Err(error) = relocate(&restored, parent, || fs::remove_file(&archive)) {
        relocate(
            &project_entries_from_dir(storage, &leftover),
            parent,
            || Ok(()),
        )?;
        return Err(error);
    }
    fs::remove_dir_all(leftover)
}

fn project_entries_from_dir(storage: &Path, directory: &Path) -> Vec<PathBuf> {
    project_entries(storage)
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| directory.join(name))
        .collect()
}

#[derive(Default, Serialize)]
pub(crate) struct StorageInfo {
    bytes: u64,
    modified_ms: Option<u64>,
    sessions: Option<usize>,
}

fn measure(path: &Path, info: &mut StorageInfo) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            measure(&entry?.path(), info)?;
        }
    } else if metadata.is_file() {
        info.bytes = info.bytes.saturating_add(metadata.len());
    }
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64);
    info.modified_ms = info.modified_ms.max(modified);
    Ok(())
}

#[tauri::command]
pub(crate) fn agent_storage_info(
    app: tauri::AppHandle,
    project_path: String,
    session_id: Option<u16>,
) -> Result<StorageInfo, String> {
    let storage = project_location(&app, &project_path, true)?.1;
    let mut info = StorageInfo::default();
    let archive = archive_path(&storage);
    let paths = if let Some(id) = session_id {
        let session = session_path(&storage, id)?;
        vec![
            session.with_extension("turns"),
            session.with_extension("receipts"),
            session.with_extension("verification.json"),
            session,
        ]
    } else if archive.is_file() {
        vec![archive]
    } else {
        info.sessions = Some(session_ids(&storage)?.len());
        project_entries(&storage)
    };
    for path in existing(&paths).map_err(|error| error.to_string())? {
        measure(&path, &mut info).map_err(|error| error.to_string())?;
    }
    Ok(info)
}

#[tauri::command]
pub(crate) fn agent_archived_projects(
    app: tauri::AppHandle,
    project_paths: Vec<String>,
) -> Result<Vec<String>, String> {
    let mut archived = Vec::new();
    for path in project_paths {
        if let Ok((_, storage)) = project_location(&app, &path, true) {
            if archive_path(&storage)
                .try_exists()
                .map_err(|error| error.to_string())?
            {
                archived.push(path);
            }
        }
    }
    Ok(archived)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum StorageAction {
    Archive,
    Restore,
    Delete,
}

/// アプリの保存データだけを移動し、作業フォルダーや参照フォルダーには書き込まない
#[tauri::command]
pub(crate) async fn agent_project_storage(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    action: StorageAction,
) -> Result<(), String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let storage = project_location(&app, &project_path, true)?.1;
    tauri::async_runtime::spawn_blocking(move || -> io::Result<()> {
        match action {
            StorageAction::Archive => archive_project(&storage),
            StorageAction::Restore => restore_project(&storage),
            StorageAction::Delete => {
                let parent = storage.parent().ok_or(io::ErrorKind::InvalidInput)?;
                let deleted = staging(&parent.join("deleted"), "project-")?;
                let mut paths = project_entries(&storage);
                paths.push(archive_path(&storage));
                relocate(&paths, &deleted, || Ok(()))
            }
        }
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

/// 対話の従来JSONと分割済み記録を一緒に退避する
#[tauri::command]
pub(crate) fn agent_delete_session(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    session_id: u16,
) -> Result<(), String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let (_, storage) = project(&app, &project_path)?;
    let path = session_path(&storage, session_id)?;
    let parent = storage.parent().ok_or("対話の保存先がありません")?;
    let deleted =
        staging(&parent.join("deleted"), "session-").map_err(|error| error.to_string())?;
    relocate(
        &[
            path.with_extension("turns"),
            path.with_extension("receipts"),
            path.with_extension("verification.json"),
            path,
        ],
        &deleted,
        || {
            if session_id == 1 {
                tempfile::NamedTempFile::new_in(parent)?
                    .persist_noclobber(storage.with_extension("session-one-deleted"))?;
            }
            Ok(())
        },
    )
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 往復・実行設定・参照先をまとめて圧縮し、元データと圧縮版を同時に保持しないことを確かめる
    #[test]
    fn project_archive_round_trip() {
        let workspace = tempfile::tempdir().unwrap();
        fs::write(workspace.path().join("source.rs"), b"source unchanged").unwrap();
        let app = tempfile::tempdir().unwrap();
        let storage = app.path().join("project.json");
        let sessions = storage.with_extension("sessions");
        fs::create_dir(&sessions).unwrap();
        fs::write(sessions.join("2.json"), b"[]").unwrap();
        fs::create_dir(sessions.join("2.turns")).unwrap();
        let data = vec![b'a'; 256 * 1024];
        fs::write(sessions.join("2.turns/0.json"), &data).unwrap();
        let references = storage.with_extension("references.json");
        fs::write(&references, b"[]").unwrap();
        fs::write(storage.with_extension("session-one-deleted"), b"").unwrap();
        assert_eq!(session_ids(&storage).unwrap(), [2]);

        archive_project(&storage).unwrap();
        let archive = archive_path(&storage);
        assert!(fs::metadata(&archive).unwrap().len() < data.len() as u64);
        assert!(!sessions.exists() && !references.exists());
        restore_project(&storage).unwrap();
        assert!(!archive.exists());
        assert_eq!(session_ids(&storage).unwrap(), [2]);
        assert!(session_path(&storage, 1).is_err());
        assert_eq!(fs::read(sessions.join("2.turns/0.json")).unwrap(), data);
        assert_eq!(fs::read(references).unwrap(), b"[]");
        assert_eq!(
            fs::read(workspace.path().join("source.rs")).unwrap(),
            b"source unchanged"
        );
    }

    // gzipの検証に失敗した場合、復元時にも展開済みのファイルを移動しない
    #[test]
    fn corrupted_archive_keeps_active_files() {
        let folder = tempfile::tempdir().unwrap();
        let storage = folder.path().join("project.json");
        fs::write(&storage, b"existing data").unwrap();
        fs::write(archive_path(&storage), b"invalid gzip").unwrap();
        assert!(restore_project(&storage).is_err());
        assert_eq!(fs::read(&storage).unwrap(), b"existing data");
    }
}
