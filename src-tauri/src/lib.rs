// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-03
// ファイル操作とAI対話のコマンドを登録し、Tauriアプリを初期化する

mod agent;
mod agent_changes;
mod agent_work_note;
mod agent_image;
mod agent_profiles;
mod agent_prompts;
mod agent_search;
mod agent_server;
mod agent_stream;
mod agent_verify;
mod app_data_migration;
mod preferences;
mod app_menu;
#[cfg(feature = "harness-bench")]
mod harness_bench;
use base64::{engine::general_purpose::STANDARD, Engine as _};
#[cfg(feature = "harness-bench")]
pub use harness_bench::run_harness_bench;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use tauri::Manager;

/// textareaとRust・WebView間の複製量を抑えるためのテキスト読み込み・保存上限
const MAX_TEXT_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_WRITE_BYTES: usize = 128 * 1024 * 1024;

/// ファイル一覧で表示する名前・種類・サイズ・更新時刻をまとめる
/// パスは開く操作へ渡し、サイズと日時は一覧の並べ替えやポップアップへ利用する
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FileEntry {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    modified_ms: u128,
    extension: String,
}

/// ステータスバーと外部更新確認で共用するファイル情報を返す
/// ファイルが消失した場合や属性へアクセスできない場合は、呼び出し側へ理由を伝える
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct FileInfo {
    size: u64,
    modified_ms: u128,
    sha256: String,
}

/// Markdown画像の埋め込みに使うData URLと元ファイルのバイト数を返す
/// バイト数はフロントエンドが40 MiBの合計上限を適用するときに使う
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MarkdownImageData {
    data_url: String,
    size: usize,
}

/// 起動時のファイル一覧に使う基準フォルダーを選ぶ
/// locationはhome、desktop、documents、customのいずれかで、custom_pathは任意の保存済みパス
/// 指定した特殊フォルダーがない環境ではホームへ戻し、必ず存在する開始位置を返す
#[tauri::command]
fn default_workspace_path(location: String, custom_path: Option<String>) -> String {
    let home = home_directory();
    let selected = match location.as_str() {
        "desktop" => dirs::desktop_dir().unwrap_or_else(|| home.join("Desktop")),
        "documents" => dirs::document_dir().unwrap_or_else(|| home.join("Documents")),
        "custom" => custom_path
            .map(PathBuf::from)
            .unwrap_or_else(|| home.clone()),
        _ => home.clone(),
    };
    if selected.is_dir() { selected } else { home }
        .to_string_lossy()
        .into_owned()
}

/// 64 MiBまでのUTF-8テキストを読み込み、BOMを除いた本文と属性・SHA-256を返す
/// 不正なUTF-8とNULを含む内容はエラーにし、同じ読み込みバイト列を外部更新比較の基準にする
#[tauri::command]
fn read_text_file(path: String) -> Result<(String, FileInfo), String> {
    let file_path = PathBuf::from(path);
    let (data, metadata) = read_bounded(&file_path, MAX_TEXT_FILE_BYTES, "テキスト", "64 MiB")?;
    let content = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&data);
    let text = std::str::from_utf8(content).map_err(|_| "UTF-8として読み込めません".to_string())?;
    if text.contains('\0') {
        return Err("NUL文字を含むファイルはテキストとして開けません".to_string());
    }
    let info = file_info_from_metadata(&metadata, format_digest(Sha256::digest(&data).as_slice()));
    Ok((text.to_string(), info))
}

/// 128 MiBまでの本文をBOMなしUTF-8で保存し、保存したバイト列のSHA-256とファイル情報を返す
/// 呼び出し元が保存先を選び、Rust側は親フォルダーを作らず指定されたファイルだけを書き換える
#[tauri::command]
fn write_text_file(
    path: String,
    content: String,
    expected: Option<FileInfo>,
    create_only: Option<bool>,
) -> Result<FileInfo, String> {
    let file_path = PathBuf::from(path);
    if content.len() > MAX_WRITE_BYTES {
        return Err(
            "MokujiCodeの書き込み上限は128 MiBです。出力を小さくして保存してください".into(),
        );
    }
    let changed = || {
        "ディスク上のファイルが変更されています。編集内容を別名で保存するか、外部更新を確認してください".to_string()
    };
    let (target, baseline, permissions) = match fs::symlink_metadata(&file_path) {
        Ok(_) => {
            if create_only == Some(true) {
                return Err(changed());
            }
            // リンク経由で開いた文書は、リンクを保ったまま実体を置き換える
            let target = file_path
                .canonicalize()
                .map_err(|error| error.to_string())?;
            let metadata = fs::metadata(&target).map_err(|error| error.to_string())?;
            if !metadata.is_file() {
                return Err("保存先は通常ファイルを指定してください".into());
            }
            let baseline = match expected {
                Some(expected) => expected,
                None => file_info(&target)?,
            };
            (target, Some(baseline), Some(metadata.permissions()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && expected.is_none() => {
            (comparable_path(&file_path), None, None)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(changed()),
        Err(error) => return Err(error.to_string()),
    };
    agent_changes::write_atomic(
        &target,
        content.as_bytes(),
        baseline.is_some(),
        permissions,
        || {
            if let Some(baseline) = &baseline {
                if file_path.canonicalize().ok().as_ref() != Some(&target)
                    || file_info(&target).ok().as_ref() != Some(baseline)
                {
                    return Err(changed());
                }
            } else if comparable_path(&file_path) != target {
                return Err(changed());
            }
            Ok(())
        },
    )?;
    file_info_for_data(&target, content.as_bytes())
}

/// 同じハンドルから属性と本文を読み、読み取り量を上限に一バイト足した位置で止める
fn read_bounded(
    path: &Path,
    limit: u64,
    label: &str,
    size: &str,
) -> Result<(Vec<u8>, fs::Metadata), String> {
    if !fs::metadata(path)
        .map_err(|error| format!("{label}の情報を取得できません: {error}"))?
        .is_file()
    {
        return Err(format!("{label}には通常ファイルを指定してください"));
    }
    let mut file = File::open(path).map_err(|error| format!("{label}を開けません: {error}"))?;
    let before = file.metadata().map_err(|error| error.to_string())?;
    if !before.is_file() {
        return Err(format!("{label}には通常ファイルを指定してください"));
    }
    let too_large = || format!("{label}の読み込み上限は{size}です");
    if before.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{label}を読み込めません: {error}"))?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    let after = file.metadata().map_err(|error| error.to_string())?;
    if after.len() != bytes.len() as u64
        || before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
    {
        return Err(format!(
            "読み込み中に{label}が更新されました。開き直してください"
        ));
    }
    Ok((bytes, after))
}

/// 指定フォルダーの直下にあるファイルとフォルダーを一覧として返す
/// 隠し項目も含めて表示し、読み取りに失敗した個別項目は一覧から飛ばす
#[tauri::command]
fn list_directory(path: String) -> Result<Vec<FileEntry>, String> {
    let directory = PathBuf::from(path);
    let entries =
        fs::read_dir(&directory).map_err(|error| format!("フォルダーを読み込めません: {error}"))?;
    let mut result = Vec::new();
    for entry in entries.flatten() {
        let item_path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let extension = item_path
            .extension()
            .map(|value| value.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let modified_ms = metadata
            .modified()
            .ok()
            .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
            .map(|value| value.as_millis())
            .unwrap_or(0);
        result.push(FileEntry {
            name,
            path: item_path.to_string_lossy().into_owned(),
            is_dir: metadata.is_dir(),
            size: if metadata.is_file() {
                metadata.len()
            } else {
                0
            },
            modified_ms,
            extension,
        });
    }
    Ok(result)
}

/// ディスク上のサイズ・更新時刻・SHA-256を読み、外部更新確認へ返す
/// 64 KiBのバッファで順に計算し、読み込み前後で属性が変わった場合は再確認を促す
#[tauri::command]
fn get_file_info(path: String) -> Result<FileInfo, String> {
    file_info(Path::new(&path))
}

/// Markdownファイルの親フォルダーを基準に画像を読み、許可形式のData URLへ変換する
/// 相対パスと絶対パスを扱い、形式をPNG・JPEG・GIF・SVG・WebP、サイズを1枚10 MiBまでに絞る
#[tauri::command]
fn read_markdown_image(
    document_path: String,
    image_path: String,
) -> Result<MarkdownImageData, String> {
    let document = PathBuf::from(document_path);
    let requested = PathBuf::from(image_path);
    let target = if requested.is_absolute() {
        requested
    } else {
        document
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(requested)
    };
    let extension = target
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mime = match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        _ => return Err("PNG・JPEG・GIF・SVG・WebP形式の画像を指定してください".to_string()),
    };
    let (bytes, _) = read_bounded(&target, 10 * 1024 * 1024, "画像", "10 MiB")?;
    Ok(MarkdownImageData {
        data_url: format!("data:{mime};base64,{}", STANDARD.encode(&bytes)),
        size: bytes.len(),
    })
}

/// Markdownリンクから渡された相対パスを元文書の場所で解決し、通常ファイルの絶対パスを返す
/// パスを正規化してタブの重複判定を安定させ、リンク先がフォルダーならエラーを伝える
#[tauri::command]
fn resolve_document_link(
    document_path: String,
    destination_path: String,
) -> Result<String, String> {
    let reference = PathBuf::from(destination_path);
    let document = PathBuf::from(document_path);
    let candidate = if reference.is_absolute() {
        reference
    } else {
        document
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(reference)
    };
    let resolved = candidate
        .canonicalize()
        .map_err(|error| format!("リンク先を確認できません: {error}"))?;
    if !resolved.is_file() {
        return Err("リンク先は通常ファイルではありません".to_string());
    }
    Ok(resolved.to_string_lossy().into_owned())
}

/// 利用者が選んだHTTP・HTTPS・メールリンクをOS標準のアプリで開く
/// スキームを限定し、WebView側から任意の実行形式を渡せない受け口にする
#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let destination = url.trim();
    let is_allowed = ["http://", "https://", "mailto:"].iter().any(|scheme| {
        destination
            .get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
    });
    if !is_allowed {
        return Err("HTTP・HTTPS・メール形式のリンクを指定してください".to_string());
    }
    tauri_plugin_opener::open_url(destination, None::<&str>)
        .map_err(|error| format!("OS標準のアプリでリンクを開けません: {error}"))
}

/// ディスク上のバイト列をストリームでSHA-256へ加え、安定したファイル情報を返す
/// ファイル内容全体をメモリへ置かず、ハッシュ中にサイズや更新時刻が変われば呼び出し側へ伝える
fn file_info(path: &Path) -> Result<FileInfo, String> {
    let mut file = File::open(path).map_err(|error| format!("ファイルを開けません: {error}"))?;
    let before = file
        .metadata()
        .map_err(|error| format!("ファイル情報を取得できません: {error}"))?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| format!("ファイルを読み取れません: {error}"))?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let after = file
        .metadata()
        .map_err(|error| format!("ファイル情報を取得できません: {error}"))?;
    if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        return Err(
            "確認中にファイルが更新されました。もう一度「更新を確認」を押してください".to_string(),
        );
    }
    Ok(file_info_from_metadata(
        &after,
        format_digest(digest.finalize().as_slice()),
    ))
}

/// 既に読み込みまたは保存で使ったバイト列から、ファイル属性とSHA-256をまとめる
/// 本文全体を再読込せずに基準値を作り、画面の再読込内容とハッシュを一致させる
fn file_info_for_data(path: &Path, data: &[u8]) -> Result<FileInfo, String> {
    let metadata =
        fs::metadata(path).map_err(|error| format!("ファイル情報を取得できません: {error}"))?;
    Ok(file_info_from_metadata(
        &metadata,
        format_digest(Sha256::digest(data).as_slice()),
    ))
}

/// ファイル属性と事前計算済みのSHA-256を公開用情報へまとめる
/// 更新時刻はUnix epochからのミリ秒で返し、フロントエンドの既存表示形式を保つ
fn file_info_from_metadata(metadata: &fs::Metadata, sha256: String) -> FileInfo {
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_millis())
        .unwrap_or(0);
    FileInfo {
        size: metadata.len(),
        modified_ms,
        sha256,
    }
}

/// SHA-256の32バイトを小文字16進表記へ変換する
/// 一定長の指紋をJSON文字列として渡し、ブラウザー側の比較を直接行える形にする
fn format_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 保存先と編集中ファイルの実パスを比較し、同じファイルならtrueを返す
/// 既存ファイルはシンボリックリンクを解決し、新規保存先は既存親フォルダーを基準に比較する
#[tauri::command]
fn same_file_path(source_path: String, destination_path: String) -> bool {
    comparable_path(Path::new(&source_path)) == comparable_path(Path::new(&destination_path))
}

/// 存在するファイルまたは親フォルダーを正規化し、保存前のパス比較に使う
/// 新規ファイルは親フォルダーだけを解決し、最後のファイル名をそのまま連結する
fn comparable_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let canonical_parent = parent
        .canonicalize()
        .unwrap_or_else(|_| parent.to_path_buf());
    canonical_parent.join(path.file_name().unwrap_or_default())
}

/// 利用者のホームフォルダーをOSごとの環境変数から求める
/// homeが取得できないシステムでは現在の作業場所を返し、空文字を開始位置にしない
fn home_directory() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

/// Tauriプラグイン、画面、Rustコマンドを登録してデスクトップアプリを起動する
/// invoke_handlerに登録した関数だけをWebViewから実行できる
#[cfg_attr(mobile, tauri::mobile_entry_point)]
fn app_context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(agent::AgentState::default())
        .manage(app_menu::GitMenuSelection::default())
        .manage(agent_server::ServerManager::default())
        .setup(|app| {
            // 表示言語や対話履歴を、新しいアプリ識別子の保存先へ引き継ぐ
            if let Err(error) = app_data_migration::migrate_legacy_app_data(app.handle()) {
                eprintln!("MokujiCode data migration: {error}");
            }
            // 保存済みの表示言語を読み、OSのメニューに反映する
            let menu = app_menu::native_menu(app.handle())?;
            app.set_menu(menu)?;
            app.state::<agent_server::ServerManager>()
                .start_automatically(app.handle());
            Ok(())
        })
        .on_menu_event(app_menu::handle_menu)
        .invoke_handler(tauri::generate_handler![
            default_workspace_path,
            read_text_file,
            write_text_file,
            list_directory,
            get_file_info,
            read_markdown_image,
            resolve_document_link,
            open_external_url,
            same_file_path,
            app_menu::set_ui_locale,
            agent_prompts::agent_prompt_settings,
            agent_prompts::agent_save_prompt,
            agent::agent_tools::agent_select_code,
            agent::agent_history::agent_sessions,
            agent::agent_project::agent_project_folder,
            agent::agent_git_menu::agent_git_menu_roots,
            agent::agent_git_menu::agent_git_menu_scope,
            agent::agent_git_menu::agent_git_menu_paths,
            agent::agent_git_menu::agent_git_menu_run,
            app_menu::set_git_menu_selection,
            agent::agent_git_repositories::agent_git_repositories,
            agent::agent_git_repositories::agent_git_repository_relative,
            agent::agent_git_repositories::agent_save_git_repositories,
            agent::agent_references::agent_references,
            agent::agent_references::agent_save_references,
            agent::agent_storage::agent_storage_info,
            agent::agent_storage::agent_archived_projects,
            agent::agent_storage::agent_project_storage,
            agent::agent_storage::agent_delete_session,
            agent::agent_history::agent_session_titles,
            agent::agent_project::agent_change_project_folder,
            agent::agent_history::agent_new_session,
            agent::agent_history::agent_history,
            agent::agent_workflow::agent_review,
            agent::agent_workflow::agent_hooks,
            agent::agent_workflow::agent_verification_history,
            agent::agent_workflow::agent_recheck,
            agent::agent_run::agent_send,
            agent_image::agent_attach_png,
            agent::agent_run::agent_approve_tool,
            agent::agent_run::agent_python_auto_approve,
            agent::agent_run::agent_auto_apply_ready,
            agent::agent_history::agent_editor_change,
            agent::agent_history::agent_apply,
            agent::agent_history::agent_delete_proposal,
            agent::agent_run::agent_cancel,
            agent::agent_context::agent_restore_context,
            agent::agent_context::agent_compact_now,
            agent::agent_context::agent_model_requests,
            agent::agent_history::agent_set_summary_note,
            agent::agent_project::agent_development,
            agent::agent_project::agent_verify_development,
            agent::agent_project::agent_save_development,
            agent::agent_project::agent_run_limits,
            agent::agent_project::agent_save_run_limits,
            agent_server::agent_server_start,
            agent_server::agent_server_stop,
            agent_server::agent_server_status,
            agent_server::agent_server_log,
            preferences::load_preferences,
            preferences::save_preferences,
            agent_profiles::agent_profiles,
            agent_profiles::agent_save_profile,
            agent_profiles::agent_choose_profile,
            agent_profiles::agent_copy_profile,
            agent_profiles::agent_delete_profile,
        ])
        .build(app_context())
        .expect("MokujiCodeの起動に失敗しました")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<agent_server::ServerManager>().shutdown();
            }
        });
}

#[cfg(test)]
mod document_tests {
    use super::*;

    // 開いた版から外部更新された場合と、削除された場合の両方で保存を止める
    #[test]
    fn normal_save_checks_the_opened_revision() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("document.txt");
        let path = file.to_string_lossy().into_owned();
        fs::write(&file, b"first").unwrap();
        let (_, baseline) = read_text_file(path.clone()).unwrap();
        fs::write(&file, b"other").unwrap();
        assert!(write_text_file(path.clone(), "editor".into(), Some(baseline), None).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"other");

        let (_, baseline) = read_text_file(path.clone()).unwrap();
        let saved = write_text_file(path.clone(), "editor".into(), Some(baseline), None).unwrap();
        assert_eq!(file_info(&file).unwrap(), saved);
        fs::remove_file(&file).unwrap();
        assert!(write_text_file(path, "editor".into(), Some(saved), None).is_err());
        assert!(!file.exists());
    }

    // 未作成として開いた文書は、外部で先に作成されたら上書きを拒否する
    #[test]
    fn create_only_save_preserves_a_new_external_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder
            .path()
            .join(".gitignore")
            .to_string_lossy()
            .into_owned();
        write_text_file(path.clone(), "*.tmp".into(), None, Some(true)).unwrap();
        assert!(write_text_file(path.clone(), "*.bak".into(), None, Some(true)).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "*.tmp");
    }

    // 上限に一致するファイルは読み、上限を超えたファイルは拒否する
    #[test]
    fn bounded_read_accepts_exact_limit() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("read.txt");
        fs::write(&file, b"1234").unwrap();
        assert_eq!(
            read_bounded(&file, 4, "テキスト", "4 B").unwrap().0,
            b"1234"
        );
        assert!(read_bounded(&file, 3, "テキスト", "3 B").is_err());
    }

    // リンクを通して保存しても、リンクの参照先と既存のアクセス権を保つ
    #[cfg(unix)]
    #[test]
    fn atomic_save_preserves_link_and_permissions() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("target");
        let link = folder.path().join("link");
        fs::write(&file, b"old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&file, &link).unwrap();
        let path = link.to_string_lossy().into_owned();
        let (_, baseline) = read_text_file(path.clone()).unwrap();
        write_text_file(path, "new".into(), Some(baseline), None).unwrap();
        assert!(link.is_symlink());
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
}

#[cfg(feature = "harness-bench")]
pub fn run_compaction_bench() -> Result<(), String> { tauri::async_runtime::block_on(agent::run_compaction_bench()) }
