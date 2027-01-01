// MokujiCode / MokujiAgent
// Copyright (C) 2026 Jun Mizutani
// 2026-12-28
// プロジェクト内のUTF-8ファイルを検索し、一致箇所と行番号をモデルへ返す
// 両アプリの同じ検索処理を保持する。変更時は両方を更新し、共通教材で照合する

use ignore::WalkBuilder;
use regex::{escape, RegexBuilder};
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

/// モデルの相対パスを作業フォルダーの範囲で解決する
pub(crate) fn tool_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = Path::new(relative);
    if relative.is_empty()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err("プロジェクト内の相対パスを指定してください".into());
    }
    let mut target = root.to_path_buf();
    for part in path.components() {
        if let Component::Normal(name) = part {
            target.push(name);
            if fs::symlink_metadata(&target)
                .map_err(|e| e.to_string())?
                .file_type()
                .is_symlink()
            {
                return Err("ツールではシンボリックリンクを開けません".into());
            }
        }
    }
    let target = target.canonicalize().map_err(|e| e.to_string())?;
    if !target.starts_with(root) {
        return Err("プロジェクトの外は読み取れません".into());
    }
    Ok(target)
}

const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SCAN_BYTES: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 5_000;
const MAX_MATCHES: usize = 1_000;
const MAX_RESULT_BYTES: usize = 64 * 1024;

/// 検索語と対象を検査し、パス・行番号・本文の抜粋を容量内で返す
pub fn search(root: &Path, arguments: &str) -> Result<Value, String> {
    let args: Value = serde_json::from_str(arguments).map_err(|e| e.to_string())?;
    let relative = args["path"].as_str().ok_or("pathを指定してください")?;
    let query = args["query"]
        .as_str()
        .filter(|q| !q.trim().is_empty() && q.len() <= 512)
        .ok_or("queryは空白以外を含む512バイト以下の文字列にしてください")?;
    let exact = match args.get("regex") {
        None | Some(Value::Bool(false)) => true,
        Some(Value::Bool(true)) => false,
        _ => return Err("regexは真偽値で指定してください".into()),
    };
    let pattern = if exact {
        escape(query)
    } else {
        query.to_owned()
    };
    let matcher = RegexBuilder::new(&pattern)
        .size_limit(512 * 1024)
        .dfa_size_limit(512 * 1024)
        .build()
        .map_err(|e| format!("検索式を確認してください: {e}"))?;
    let scope = tool_path(root, relative)?;
    if !scope.is_file() && !scope.is_dir() {
        return Err("通常ファイルかフォルダーを指定してください".into());
    }
    let mut walk = WalkBuilder::new(if scope.is_file() {
        scope.as_path()
    } else {
        root
    });
    let filter_scope = scope.clone();
    // ルートのignoreを読み、対象ディレクトリへ向かう経路と配下だけをたどる
    walk.parents(false)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .follow_links(false)
        .sort_by_file_path(|a, b| a.cmp(b))
        .hidden(true)
        .filter_entry(move |entry| {
            entry.path().starts_with(&filter_scope) || filter_scope.starts_with(entry.path())
        });
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut matches = Vec::new();
    let mut scanned = 0;
    let mut result_bytes = 0;
    let mut skipped = 0;
    let mut truncated = false;
    'scan: for (index, entry) in walk.build().enumerate() {
        if index >= MAX_ENTRIES || Instant::now() >= deadline {
            truncated = true;
            break;
        }
        let Ok(entry) = entry else {
            skipped += 1;
            continue;
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Some(path) = entry.path().strip_prefix(root).ok().and_then(Path::to_str) else {
            skipped += 1;
            continue;
        };
        let Ok(path) = tool_path(root, path) else {
            skipped += 1;
            continue;
        };
        let Ok(file) = fs::File::open(path) else {
            skipped += 1;
            continue;
        };
        let Ok(metadata) = file.metadata() else {
            skipped += 1;
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES as u64 {
            skipped += 1;
            continue;
        }
        if metadata.len() > (MAX_SCAN_BYTES - scanned) as u64 {
            truncated = true;
            break;
        }
        let mut bytes = Vec::new();
        if file
            .take((MAX_FILE_BYTES.min(MAX_SCAN_BYTES - scanned)) as u64 + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            skipped += 1;
            continue;
        }
        scanned += bytes.len();
        if scanned > MAX_SCAN_BYTES {
            truncated = true;
            break;
        }
        if bytes.len() > MAX_FILE_BYTES || bytes.contains(&0) {
            skipped += 1;
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            skipped += 1;
            continue;
        };
        let relative_file = entry
            .path()
            .strip_prefix(root)
            .unwrap_or(entry.path())
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        for (line_number, line) in text.split('\n').enumerate() {
            if Instant::now() >= deadline {
                truncated = true;
                break 'scan;
            }
            let Some(found) = matcher.find(line) else {
                continue;
            };
            let start = line[..found.start()]
                .char_indices()
                .rev()
                .nth(39)
                .map(|(i, _)| i)
                .unwrap_or(0);
            let excerpt: String = line[start..]
                .trim_end_matches('\r')
                .chars()
                .take(240)
                .collect();
            let item = json!({"path":relative_file,"line":line_number + 1,"excerpt":excerpt});
            result_bytes += item.to_string().len() + 1;
            if matches.len() >= MAX_MATCHES || result_bytes > MAX_RESULT_BYTES {
                truncated = true;
                break 'scan;
            }
            matches.push(item);
        }
    }
    Ok(
        json!({"path":relative,"matches":matches,"truncated":truncated,"skipped_files_or_entries":skipped}),
    )
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    /// 短い行では件数、長い行では返却サイズが先に上限に達することを確かめる
    #[test]
    fn search_stops_at_first_limit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for (width, rows) in [(1, 1000), (1, 1001), (240, 1000)] {
            fs::write(
                root.join("a"),
                format!("{}\n", "x".repeat(width)).repeat(rows),
            )
            .unwrap();
            let result = search(&root, r#"{"path":"a","query":"x"}"#).unwrap();
            let items = result["matches"].as_array().unwrap();
            assert_eq!(result["truncated"], rows > 1000 || width > 1);
            if width == 1 {
                assert_eq!(items.len(), 1000);
            } else {
                assert!((101..1000).contains(&items.len()));
                assert!(result["matches"].to_string().len() <= 65_536);
            }
        }
    }
}
