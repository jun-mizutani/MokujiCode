// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-12-05
// モデルの変更案を組み立て、利用者の承認後にディスク上の版を照合して適用する

use crate::agent::tool_path;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    ops::Range,
    path::{Path, PathBuf},
};

const MAX_FILE: usize = 256 * 1024;
const MAX_EDIT: usize = 64 * 1024;
const MAX_EDIT_ARGUMENTS: usize = 256 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    pub path: String,
    pub old_text: String,
    pub new_text: String,
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) work_note: Option<crate::agent_work_note::WorkNote>,
    #[serde(default)]
    pub directory: bool,
    // 新規作成では範囲と元の版を持たない
    lines: Option<(usize, usize)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    line_text_was_unique: Option<bool>,
    revision: Option<String>,
    result_revision: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Proposal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    full_replacement: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    replacements: Vec<Replacement>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Replacement {
    before: String,
    after: String,
}

impl Proposal {
    /// 編集タブで複数候補を重ねた結果を、次の候補の照合に使えるように記録する
    pub(crate) fn mark_editor_applied(&mut self, after: &str) {
        self.result_revision = digest(after);
        self.applied = true;
    }

    /// 一括候補の各置換を優先し、行の途中で変わる値を共有できる短い抜粋にする
    pub(crate) fn change_excerpts(&self) -> Vec<(&str, String)> {
        let files = if self.files.is_empty() {
            std::slice::from_ref(self)
        } else {
            &self.files
        };
        files
            .iter()
            .flat_map(|file| {
                let fragments = if file.replacements.is_empty() {
                    change_excerpt(&file.old_text, &file.new_text)
                        .into_iter()
                        .collect()
                } else {
                    file.replacements
                        .iter()
                        .filter_map(|part| change_excerpt(&part.before, &part.after))
                        .take(3)
                        .collect::<Vec<_>>()
                };
                fragments.into_iter().map(|text| (file.path.as_str(), text))
            })
            .take(3)
            .collect()
    }

    /// 単独候補とグループ候補が対象とするパスを列挙する
    pub fn paths(&self) -> Vec<&str> {
        if self.files.is_empty() {
            vec![&self.path]
        } else {
            self.files.iter().map(|file| file.path.as_str()).collect()
        }
    }

    /// 一括候補では各ファイル、単独候補では候補自身の保存結果を版照合に使う
    pub(crate) fn file_results(&self) -> impl Iterator<Item = (&str, &str)> {
        let files = if self.files.is_empty() {
            std::slice::from_ref(self)
        } else {
            &self.files
        };
        files
            .iter()
            .filter(|file| !file.directory)
            .map(|file| (file.path.as_str(), file.result_revision.as_str()))
    }
}

/// 最初の変更位置を基準に前後の文脈を切り出し、長い同一接頭部で変更値が隠れるのを防ぐ
fn change_excerpt(old: &str, new: &str) -> Option<String> {
    if old == new {
        return None;
    }
    let before: Vec<_> = old.chars().collect();
    let after: Vec<_> = new.chars().collect();
    let prefix = before
        .iter()
        .zip(&after)
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = before[prefix..]
        .iter()
        .rev()
        .zip(after[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let excerpt = |chars: &[char]| {
        let limit = 64;
        let context = 12;
        let (start, end) = if chars.len() <= limit {
            (0, chars.len())
        } else {
            let start = prefix.saturating_sub(context);
            (
                start,
                (start + limit).min(chars.len() - suffix.saturating_sub(context)),
            )
        };
        let mut text = String::new();
        if start > 0 {
            text.push('…');
        }
        text.extend(chars[start..end].iter().map(|ch| {
            if matches!(ch, '\n' | '\r') {
                '↵'
            } else {
                *ch
            }
        }));
        if end < chars.len() {
            text.push('…');
        }
        text
    };
    if before.is_empty() {
        return Some(format!("+{}", excerpt(&after)));
    }
    if after.is_empty() {
        return Some(format!("−{}", excerpt(&before)));
    }
    Some(format!("{} → {}", excerpt(&before), excerpt(&after)))
}

/// UTF-8バイト列の版を、読み取りツールと同じ形式で計算する
pub(crate) fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// 保存記録の復旧時に、実ファイルが候補の変更前・変更後・別の版のどれかを調べる
pub(crate) fn observed_versions(root: &Path, proposal: &Proposal) -> Vec<(String, &'static str)> {
    if !proposal.files.is_empty() {
        return proposal
            .files
            .iter()
            .flat_map(|file| observed_versions(root, file))
            .collect();
    }
    let state = if proposal.directory {
        match directory_destination(root, &proposal.path) {
            Ok((_, true)) => "result",
            Ok((_, false)) => "original",
            Err(_) => "conflict",
        }
    } else {
        match destination(root, &proposal.path) {
            Ok(path) => match fs::symlink_metadata(&path) {
                Ok(_) => match baseline(&path).map(|(text, _)| digest(&text)) {
                    Ok(version) if version == proposal.result_revision => "result",
                    Ok(version) if proposal.revision.as_deref() == Some(&version) => "original",
                    _ => "conflict",
                },
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        && proposal.revision.is_none() =>
                {
                    "original"
                }
                _ => "conflict",
            },
            Err(_) => "conflict",
        }
    };
    vec![(proposal.path.clone(), state)]
}

/// 先頭の現在フォルダー指定を除き、候補と成果物に共通のプロジェクト相対パスを返す
pub(crate) fn normalize_relative(relative: &str) -> Result<&str, String> {
    let relative = relative.trim_start_matches("./");
    if relative.contains(['\\', ':'])
        || relative
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return Err("プロジェクト内の相対パスを指定してください".into());
    }
    Ok(relative)
}

/// 既存の実ディレクトリを順に確認し、作成できる最初の不足フォルダーを返す
pub fn missing_parent(root: &Path, relative: &str) -> Option<String> {
    let relative = normalize_relative(relative).ok()?;
    let (parent, _) = relative.rsplit_once('/')?;
    let mut prefix = String::new();
    let mut current = root.to_path_buf();
    for part in parent.split('/') {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        let candidate = current.join(part);
        match fs::symlink_metadata(&candidate) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
                current = tool_path(root, &prefix).ok()?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(prefix),
            _ => return None,
        }
    }
    None
}

/// フォルダー候補を作る前と適用時に、既存の親と作成先の種類を確かめる
fn directory_destination(root: &Path, relative: &str) -> Result<(PathBuf, bool), String> {
    let relative = normalize_relative(relative)?;
    let (parent, leaf) = relative.rsplit_once('/').unwrap_or((".", relative));
    let parent = tool_path(root, parent)?;
    if !parent.is_dir() {
        return Err("親フォルダーを確認してください".into());
    }
    let target = parent.join(leaf);
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
            Ok((tool_path(root, relative)?, true))
        }
        Ok(_) => Err("作成先に実フォルダー以外の項目があります".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((target, false)),
        Err(error) => Err(error.to_string()),
    }
}

/// 実フォルダー内の相対パスを解決し、未使用の名前も作成候補として取り扱う
fn destination(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let relative = normalize_relative(relative)?;
    let (parent, name) = relative.rsplit_once('/').unwrap_or((".", relative));
    let directory = tool_path(root, parent)?;
    if !directory.is_dir() {
        return Err("親フォルダーを確認してください".into());
    }
    let target = directory.join(name);
    match fs::symlink_metadata(&target) {
        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
            Err("保存先には通常ファイルを指定してください".into())
        }
        Ok(_) => tool_path(root, relative),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(target),
        Err(error) => Err(error.to_string()),
    }
}

/// 編集対象の通常ファイルを上限付きで読み、テキストと属性を取り出す
fn baseline(path: &Path) -> Result<(String, fs::Permissions), String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("通常ファイルを指定してください".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_FILE || bytes.contains(&0) {
        return Err("256 KiB以内のUTF-8テキストを指定してください".into());
    }
    Ok((
        String::from_utf8(bytes).map_err(|e| e.to_string())?,
        metadata.permissions(),
    ))
}

/// 読み取りツールと同じ1始まりの行番号を、両端を含む置換範囲へ変換する
fn line_range(text: &str, start: usize, end: usize) -> Result<Range<usize>, String> {
    if start == 0 || end < start {
        return Err("行範囲を確認してください".into());
    }
    let mut offsets =
        std::iter::once(0).chain(text.match_indices('\n').map(|(index, _)| index + 1));
    let first = offsets
        .nth(start - 1)
        .ok_or("開始行がファイルの末尾を超えています")?;
    let past_last = match offsets.nth(end - start) {
        Some(index) => index,
        None if end == text.bytes().filter(|byte| *byte == b'\n').count() + 1 => text.len(),
        None => return Err("終了行がファイルの末尾を超えています".into()),
    };
    Ok(first..past_last)
}

/// 元の行末とファイルのBOMを保ちながら、指定された本文へ置き換える
fn replacement(old: &str, new: &str) -> String {
    let line_ending = if old.contains("\r\n") { "\r\n" } else { "\n" };
    let mut replacement = new
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', line_ending);
    if !replacement.is_empty() && old.ends_with('\n') && !replacement.ends_with('\n') {
        replacement.push_str(line_ending);
    }
    if old.starts_with('\u{feff}') {
        replacement.insert(0, '\u{feff}');
    }
    replacement
}

/// 置換後のファイル容量も検査し、プレビューと適用で同じ本文を使う
fn edited_text(text: &str, range: Range<usize>, replacement: &str) -> Result<String, String> {
    if replacement.contains('\0') || text.len() - range.len() + replacement.len() > MAX_FILE {
        return Err("変更後はNULを含まない256 KiB以内のUTF-8テキストにしてください".into());
    }
    let mut result = text.to_owned();
    result.replace_range(range, replacement);
    Ok(result)
}

/// 変更をディスクに書かず、候補IDと照合用の版を作成する
pub fn propose(root: &Path, name: &str, arguments: &str) -> Result<Proposal, String> {
    // モデルが送った置換要求の全体をUTF-8で計数する。保存用データには元ファイルの複製も含まれる
    if matches!(name, "propose_edit" | "propose_edits" | "propose_edit_lines")
        && arguments.len() > MAX_EDIT_ARGUMENTS
    {
        return Err("置換の実行要求は262,144バイト以下にしてください".into());
    }
    let mut args: Value = serde_json::from_str(arguments).map_err(|e| e.to_string())?;
    let note = if matches!(name, "propose_file" | "propose_edit" | "propose_edit_lines" | "propose_edits") {
        args.as_object_mut().and_then(|map| map.remove("work_note"))
            .and_then(|value| crate::agent_work_note::WorkNote::parse(&value))
    } else { None };
    let mut proposal = propose_content(root, name, args)?;
    proposal.work_note = note;
    Ok(proposal)
}

/// 付随情報を除いた引数で、従来どおりパス、版、置換範囲を照合する
fn propose_content(root: &Path, name: &str, args: Value) -> Result<Proposal, String> {
    if name == "propose_edits" {
        return propose_edits(root, &args);
    }
    if name == "propose_edit" {
        let group = propose_edits(root, &serde_json::json!({"edits":[args],"creates":[]}))?;
        let mut proposal = group
            .files
            .into_iter()
            .next()
            .ok_or("置換候補を作成できません")?;
        proposal.id = group.id;
        return Ok(proposal);
    }
    let path =
        normalize_relative(args["path"].as_str().ok_or("pathを指定してください")?)?.to_owned();
    let id = uuid::Uuid::new_v4().to_string();
    if name == "create_directory" {
        let (_, exists) = directory_destination(root, &path)?;
        return Ok(Proposal {
            id,
            path,
            old_text: String::new(),
            new_text: String::new(),
            applied: exists,
            directory: true,
            lines: None,
            line_text_was_unique: None,
            revision: None,
            result_revision: String::new(),
            work_note: None,
            files: Vec::new(),
            full_replacement: None,
            replacements: Vec::new(),
        });
    }
    let target = destination(root, &path)?;
    if name == "propose_file" {
        let content = args["content"]
            .as_str()
            .ok_or("contentを指定してください")?;
        if content.len() > MAX_FILE || content.contains('\0') || content.starts_with('\u{feff}') {
            return Err("本文はBOM・NULを含まない256 KiB以内のUTF-8テキストにしてください".into());
        }
        match fs::symlink_metadata(&target) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => return Err("保存先には既存の項目があります".into()),
            Err(error) => return Err(error.to_string()),
        }
        return Ok(Proposal {
            id,
            path,
            old_text: String::new(),
            new_text: content.to_owned(),
            applied: false,
            directory: false,
            lines: None,
            line_text_was_unique: None,
            revision: None,
            result_revision: digest(content),
            work_note: None,
            files: Vec::new(),
            full_replacement: None,
            replacements: Vec::new(),
        });
    }
    let (text, _) = baseline(&target)?;
    let revision = args["revision"]
        .as_str()
        .ok_or("read_fileのrevisionを指定してください")?;
    if revision.starts_with("editor:") {
        return Err(
            "未保存の版です。利用者の保存後にディスクから対象行を読み直してください".into(),
        );
    }
    if digest(&text) != revision {
        return Err("ファイルの版が変わりました。対象行を読み直してください".into());
    }
    let number = |key: &str| {
        args[key]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("開始行と終了行を指定してください")
    };
    let lines = (number("start_line")?, number("end_line")?);
    let range = line_range(&text, lines.0, lines.1)?;
    let old_text = text[range.clone()].to_owned();
    let raw = args["new_text"]
        .as_str()
        .ok_or("new_textを指定してください")?;
    if raw.starts_with('\u{feff}') {
        return Err("置換本文の先頭BOMはアプリが保持します".into());
    }
    let new_text = replacement(&old_text, raw);
    if old_text.len() > MAX_EDIT || new_text.len() > MAX_EDIT || old_text == new_text {
        return Err("変更前後は各64 KiB以内とし、実際に変更する範囲を指定してください".into());
    }
    let line_text_was_unique = !old_text.is_empty() && text.find(&old_text) == text.rfind(&old_text);
    let result = edited_text(&text, range, &new_text)?;
    Ok(Proposal {
        id,
        path,
        old_text,
        new_text,
        applied: false,
        directory: false,
        lines: Some(lines),
        line_text_was_unique: Some(line_text_was_unique),
        revision: Some(revision.to_owned()),
        result_revision: digest(&result),
        work_note: None,
        files: Vec::new(),
        full_replacement: None,
        replacements: Vec::new(),
    })
}

/// 置換位置を元の版から一度に求め、重複を検査して新規作成候補とまとめる
fn propose_edits(root: &Path, args: &Value) -> Result<Proposal, String> {
    let entries = |key: &str| match args.get(key) {
        None => Ok(&[][..]),
        Some(value) => value
            .as_array()
            .map(Vec::as_slice)
            .ok_or("editsとcreatesには配列を指定してください"),
    };
    let edits = entries("edits")?;
    let creates = entries("creates")?;
    if !(1..=16).contains(&(edits.len() + creates.len())) {
        return Err("置換と新規作成を合わせて1〜16件指定してください".into());
    }
    let mut groups = std::collections::BTreeMap::<&str, Vec<&Value>>::new();
    for edit in edits {
        groups
            .entry(normalize_relative(
                edit["path"].as_str().ok_or("pathを指定してください")?,
            )?)
            .or_default()
            .push(edit);
    }
    let mut files = Vec::new();
    let mut targets = std::collections::HashSet::new();
    for (path, edits) in groups {
        let target = destination(root, path)?;
        if !targets.insert(target.to_string_lossy().to_lowercase()) {
            return Err(format!("同じ対象が複数のパスで指定されています: {path}"));
        }
        let (original, _) = baseline(&target).map_err(|error| format!("{path}: {error}"))?;
        let mut changes = Vec::new();
        for edit in edits {
            let old = edit["old_text"]
                .as_str()
                .ok_or("old_textを指定してください")?;
            let new = edit["new_text"]
                .as_str()
                .ok_or("new_textを指定してください")?;
            let first = old
                .chars()
                .next()
                .ok_or("変更前の文字列を指定してください")?;
            if old == new
                || old.len() > MAX_EDIT
                || new.len() > MAX_EDIT
                || new.contains(['\0', '\u{feff}'])
                || old.contains('\u{feff}')
            {
                return Err(format!(
                    "{path}: 変更前後は各64 KiB以内で実際に変更する箇所を指定してください"
                ));
            }
            let start = original
                .find(old)
                .ok_or_else(|| format!("{path}: 元の文字列が見つかりません"))?;
            if original[start + first.len_utf8()..].contains(old) {
                return Err(format!("{path}: 元の文字列が一意に見つかりません"));
            }
            changes.push((start..start + old.len(), old, new));
        }
        changes.sort_by_key(|(range, _, _)| range.start);
        if changes
            .windows(2)
            .any(|pair| pair[0].0.end > pair[1].0.start)
        {
            return Err(format!("{path}: 置換範囲が重なっています"));
        }
        let mut result = original.clone();
        for (range, _, new) in changes.iter().rev() {
            result.replace_range(range.clone(), new);
        }
        if result.len() > MAX_FILE {
            return Err(format!(
                "{path}: 変更後のファイルは256 KiB以内にしてください"
            ));
        }
        files.push(Proposal {
            id: uuid::Uuid::new_v4().to_string(),
            path: path.to_owned(),
            old_text: changes
                .iter()
                .map(|(_, old, _)| *old)
                .collect::<Vec<_>>()
                .join("\n…\n"),
            new_text: changes
                .iter()
                .map(|(_, _, new)| *new)
                .collect::<Vec<_>>()
                .join("\n…\n"),
            applied: false,
            directory: false,
            lines: None,
            line_text_was_unique: None,
            revision: Some(digest(&original)),
            result_revision: digest(&result),
            work_note: None,
            files: Vec::new(),
            full_replacement: Some(result),
            replacements: if changes.len() > 1 {
                changes
                    .iter()
                    .map(|(_, old, new)| Replacement {
                        before: (*old).to_owned(),
                        after: (*new).to_owned(),
                    })
                    .collect()
            } else {
                Vec::new()
            },
        });
    }
    for create in creates {
        let file = propose(root, "propose_file", &create.to_string())?;
        let target = destination(root, &file.path)?;
        if !targets.insert(target.to_string_lossy().to_lowercase()) {
            return Err(format!("同じ対象が複数回指定されています: {}", file.path));
        }
        files.push(file);
    }
    let group = Proposal {
        work_note: None,
        id: uuid::Uuid::new_v4().to_string(),
        path: files[0].path.clone(),
        old_text: String::new(),
        new_text: String::new(),
        applied: false,
        directory: false,
        lines: None,
        line_text_was_unique: None,
        revision: None,
        result_revision: String::new(),
        files,
        full_replacement: None,
        replacements: Vec::new(),
    };
    Ok(group)
}

const REBASE_CONFLICT: &str =
    "変更箇所が重なっているか一意に特定できません。最新の版から候補を作り直してください";

/// 置換元を一意に特定し、すべての範囲を照合してから末尾側から置き換える
fn merge_replacements(text: &str, edits: &[(&str, &str)]) -> Result<String, String> {
    let mut changes = Vec::with_capacity(edits.len());
    for &(before, after) in edits {
        let first = before.chars().next().ok_or(REBASE_CONFLICT)?;
        let start = text.find(before).ok_or(REBASE_CONFLICT)?;
        if text[start + first.len_utf8()..].contains(before) {
            return Err(REBASE_CONFLICT.into());
        }
        changes.push((start..start + before.len(), after));
    }
    changes.sort_by_key(|(range, _)| range.start);
    if changes
        .windows(2)
        .any(|pair| pair[0].0.end > pair[1].0.start)
    {
        return Err(REBASE_CONFLICT.into());
    }
    let mut result = text.to_owned();
    for (range, after) in changes.into_iter().rev() {
        result.replace_range(range, after);
    }
    if result.len() > MAX_FILE || result.contains('\0') {
        return Err("変更後はNULを含まない256 KiB以内のUTF-8テキストにしてください".into());
    }
    Ok(result)
}

/// 旧形式の一括候補は、表示用の区切りで復元した原文が保存済みの版と一致する場合に限り使う
fn proposal_replacements(proposal: &Proposal) -> Result<Vec<(&str, &str)>, String> {
    const SEPARATOR: &str = "\n…\n";
    if !proposal.replacements.is_empty() {
        return Ok(proposal
            .replacements
            .iter()
            .map(|edit| (edit.before.as_str(), edit.after.as_str()))
            .collect());
    }
    if proposal.lines.is_some() || !proposal.old_text.contains(SEPARATOR) {
        return Ok(vec![(
            proposal.old_text.as_str(),
            proposal.new_text.as_str(),
        )]);
    }
    let old: Vec<_> = proposal.old_text.split(SEPARATOR).collect();
    let new: Vec<_> = proposal.new_text.split(SEPARATOR).collect();
    if old.len() != new.len() || old.len() > 16 {
        return Err(REBASE_CONFLICT.into());
    }
    let result = proposal
        .full_replacement
        .as_deref()
        .ok_or(REBASE_CONFLICT)?;
    let reverse: Vec<_> = new.iter().copied().zip(old.iter().copied()).collect();
    let original = merge_replacements(result, &reverse).map_err(|_| REBASE_CONFLICT)?;
    if proposal.revision.as_deref() != Some(digest(&original).as_str()) {
        return Err(REBASE_CONFLICT.into());
    }
    let edits: Vec<_> = old.into_iter().zip(new).collect();
    if merge_replacements(&original, &edits)? != result {
        return Err(REBASE_CONFLICT.into());
    }
    Ok(edits)
}

/// 編集タブだけに反映する単独候補。保存済みの版はそのまま保つ
pub(crate) fn editor_target(root: &Path, proposal: &Proposal) -> Result<PathBuf, String> {
    if proposal.applied || proposal.directory || !proposal.files.is_empty() || proposal.revision.is_none() {
        return Err("確認待ちの既存ファイル一件を選んでください".into());
    }
    checked_file(root, proposal, &[])
}

/// 行番号の異なる版では、元から一意だった文字列が現在も行全体を占める場合だけ使う
/// 現在の一致件数と他の置換との重なりは merge_replacements で検査する
fn check_moved_lines(proposal: &Proposal, text: &str, known: bool) -> Result<(), String> {
    if proposal.lines.is_none() {
        return Ok(());
    }
    let old = &proposal.old_text;
    let start = text.find(old).ok_or(REBASE_CONFLICT)?;
    if !known || proposal.line_text_was_unique != Some(true)
        || (start > 0 && !text[..start].ends_with('\n'))
        || (start + old.len() != text.len() && !old.ends_with('\n'))
    {
        return Err(REBASE_CONFLICT.into());
    }
    Ok(())
}

/// ディスクの外部更新を検出してから、タブの現在の本文に差分を重ねる
pub(crate) fn editor_change(root: &Path, proposal: &Proposal, expected: &crate::FileInfo, text: &str, known: bool) -> Result<String, String> {
    let path = editor_target(root, proposal)?;
    if &crate::file_info(&path)? != expected {
        return Err("ディスク上の変更を確認してください".into());
    }
    if text.len() > MAX_FILE || text.contains('\0') {
        return Err("256 KiB以内のUTF-8テキストを指定してください".into());
    }
    let current = digest(text);
    if current == proposal.result_revision {
        return Err("この変更はすでに反映されています".into());
    }
    if proposal.revision.as_ref() != Some(&current) {
        // 手編集や直前の候補で行が移動した場合、元の本文が一意に残る箇所だけを使う
        check_moved_lines(proposal, text, known)?;
        return merge_replacements(text, &proposal_replacements(proposal)?);
    }
    let after = if let Some((first, last)) = proposal.lines {
        edited_text(text, line_range(text, first, last)?, &proposal.new_text)?
    } else {
        proposal.full_replacement.clone().ok_or(REBASE_CONFLICT)?
    };
    if digest(&after) != proposal.result_revision {
        return Err(REBASE_CONFLICT.into());
    }
    Ok(after)
}

/// 先に適用済みの候補で保存した版に限り、元の置換箇所を照合して候補を組み直す
pub(crate) fn rebase_known_changes(
    root: &Path,
    proposal: &mut Proposal,
    dirty_paths: &[String],
    saved_revisions: &HashMap<String, HashSet<String>>,
) -> Result<bool, String> {
    if proposal.directory {
        return Ok(false);
    }
    if !proposal.files.is_empty() {
        let mut changed = false;
        for file in &mut proposal.files {
            changed |= rebase_known_changes(root, file, dirty_paths, saved_revisions)
                .map_err(|error| format!("{}: {error}", file.path))?;
        }
        return Ok(changed);
    }
    let Some(revision) = proposal.revision.as_deref() else {
        return Ok(false);
    };
    let path = checked_file(root, proposal, dirty_paths)?;
    let (text, _) = baseline(&path)?;
    let current = digest(&text);
    if current == revision || current == proposal.result_revision {
        return Ok(false);
    }
    if !saved_revisions
        .get(&proposal.path)
        .is_some_and(|known| known.contains(&current))
    {
        return Err("ファイルが変更されています。最新の版から候補を作り直してください".into());
    }
    check_moved_lines(proposal, &text, true)?;
    let edits = proposal_replacements(proposal)?;
    // 表示用の連結文字列へ戻さず、再試行にも同じ置換単位を使う
    let replacements = edits
        .iter()
        .map(|(before, after)| Replacement {
            before: (*before).to_owned(),
            after: (*after).to_owned(),
        })
        .collect();
    let updated = merge_replacements(&text, &edits)?;
    proposal.revision = Some(current);
    proposal.result_revision = digest(&updated);
    proposal.full_replacement = Some(updated);
    proposal.lines = None;
    proposal.replacements = replacements;
    Ok(true)
}

/// グループの全保存先を、最初の書き込みより前に照合する
pub fn preflight(root: &Path, proposal: &Proposal, dirty_paths: &[String]) -> Result<(), String> {
    let path = checked_file(root, proposal, dirty_paths)?;
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            let current = digest(&baseline(&path)?.0);
            if current == proposal.result_revision
                || proposal.revision.as_deref() == Some(current.as_str())
            {
                Ok(())
            } else {
                Err("ディスク上のファイルが候補作成時から変更されています".into())
            }
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound && proposal.revision.is_none() =>
        {
            Ok(())
        }
        Err(error) => Err(error.to_string()),
    }
}

/// 未保存の編集タブを保護しながらファイル候補の保存先を解決する
fn checked_file(
    root: &Path,
    proposal: &Proposal,
    dirty_paths: &[String],
) -> Result<PathBuf, String> {
    let path = destination(root, &proposal.path)?;
    if dirty_paths.iter().any(|dirty| {
        let dirty = Path::new(dirty);
        dirty == path || dirty.canonicalize().ok().as_ref() == Some(&path)
    }) {
        return Err("対象ファイルに未保存の編集があります。先にエディタで保存してください".into());
    }
    Ok(path)
}

/// 一時ファイルを同じフォルダーに作成し、書き終えた本文だけを最終パスへ公開する
pub fn write_atomic(
    path: &Path,
    bytes: &[u8],
    overwrite: bool,
    permissions: Option<fs::Permissions>,
    validate: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or("保存先の親がありません")?)
        .map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    if let Some(value) = permissions {
        file.as_file()
            .set_permissions(value)
            .map_err(|e| e.to_string())?;
    }
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    validate()?;
    if overwrite {
        file.persist(path)
    } else {
        file.persist_noclobber(path)
    }
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 保存前に元の版を再確認し、現在の対象が確認時の本文と同じ場合だけ適用する
pub fn apply(root: &Path, proposal: &Proposal, dirty_paths: &[String]) -> Result<PathBuf, String> {
    if proposal.directory {
        let (path, exists) = directory_destination(root, &proposal.path)?;
        if !exists {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let (_, now_exists) = directory_destination(root, &proposal.path)?;
                    if !now_exists {
                        return Err(error.to_string());
                    }
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        return Ok(path);
    }
    let path = checked_file(root, proposal, dirty_paths)?;
    if let Some(revision) = proposal.revision.as_deref() {
        let (text, permissions) = baseline(&path)?;
        if digest(&text) == proposal.result_revision {
            return Ok(path);
        }
        if digest(&text) != revision {
            return Err("ファイルが変更されています。最新の版から候補を作り直してください".into());
        }
        let result = if let Some(lines) = proposal.lines {
            let range = line_range(&text, lines.0, lines.1)?;
            edited_text(&text, range, &proposal.new_text)?
        } else {
            proposal
                .full_replacement
                .clone()
                .ok_or("置換後の本文がありません")?
        };
        if digest(&result) != proposal.result_revision {
            return Err("候補の内容を再確認してください".into());
        }
        write_atomic(&path, result.as_bytes(), true, Some(permissions), || {
            let current = destination(root, &proposal.path)?;
            if current != path || digest(&baseline(&current)?.0) != revision {
                return Err("保存前に対象が変更されました".into());
            }
            Ok(())
        })?;
    } else {
        if path.is_file() && digest(&baseline(&path)?.0) == proposal.result_revision {
            return Ok(path);
        }
        if digest(&proposal.new_text) != proposal.result_revision {
            return Err("候補の内容を再確認してください".into());
        }
        write_atomic(&path, proposal.new_text.as_bytes(), false, None, || {
            if destination(root, &proposal.path)? != path {
                return Err("保存先が変更されました".into());
            }
            Ok(())
        })?;
    }
    Ok(path)
}

/// 一括候補の全対象を先に検査し、途中の保存に失敗した場合は書き込み済みのパスと理由を返す
pub(crate) fn apply_files(
    root: &Path,
    proposal: &Proposal,
    dirty_paths: &[String],
) -> (Vec<PathBuf>, Option<String>) {
    if proposal.files.is_empty() {
        return match apply(root, proposal, dirty_paths) {
            Ok(path) => (vec![path], None),
            Err(error) => (Vec::new(), Some(error)),
        };
    }
    for file in &proposal.files {
        if let Err(error) = preflight(root, file, dirty_paths) {
            return (Vec::new(), Some(format!("{}: {error}", file.path)));
        }
    }
    let mut saved = Vec::new();
    for file in &proposal.files {
        match apply(root, file, dirty_paths) {
            Ok(path) => saved.push(path),
            Err(error) => return (saved, Some(format!("{}: {error}", file.path))),
        }
    }
    (saved, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 一括要求の上限は、変更するファイルの元の大きさや履歴の形式に左右されない
    #[test]
    fn batch_argument_bytes_and_independent_file_sizes() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let mut edits = Vec::new();
        for n in 0..5 {
            let path = format!("{n}.txt");
            fs::write(root.join(&path), format!("old{}", "x".repeat(MAX_FILE - 3))).unwrap();
            edits.push(json!({"path":path,"old_text":"old","new_text":"new"}));
        }
        let mut args = json!({"edits":edits}).to_string();
        args.push_str(&" ".repeat(MAX_EDIT_ARGUMENTS - args.len()));
        assert_eq!(propose(&root, "propose_edits", &args).unwrap().files.len(), 5);
        args.push(' ');
        for name in ["propose_edits", "propose_edit", "propose_edit_lines"] {
            assert!(propose(&root, name, &args).err().unwrap().contains("262,144"));
        }
    }

    /// 新規作成だけの候補でも件数と最終保存先の衝突を一括で検査する
    #[test]
    fn batch_create_limits_and_collision() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let batch = |n| {
            let files = (1..=n).map(|i| json!({"path":format!("{i}.txt"),"content":i.to_string()})).collect::<Vec<_>>();
            propose(&root, "propose_edits", &json!({"creates":files}).to_string())
        };
        assert!(batch(0).is_err());
        assert!(batch(1).is_ok());
        assert!(batch(17).is_err());
        let group = batch(16).unwrap();
        fs::write(root.join("16.txt"), "external").unwrap();
        assert!(apply_files(&root, &group, &[]).1.is_some());
        assert!(!root.join("1.txt").exists());
        assert_eq!(fs::read_to_string(root.join("16.txt")).unwrap(), "external");
        fs::remove_file(root.join("16.txt")).unwrap();
        let (saved, error) = apply_files(&root, &group, &[]);
        assert!(error.is_none());
        assert_eq!(saved.len(), 16);
        for i in 1..=16 {
            assert_eq!(fs::read_to_string(root.join(format!("{i}.txt"))).unwrap(), i.to_string());
        }
    }

    /// 同じ版から作った候補を順に適用し、行番号がずれても別の変更を保てる
    #[test]
    fn duplicate_lines_stay_ambiguous_after_another_change() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let path = root.join("main.txt");
        let original = "same\nsame\n";
        fs::write(&path, original).unwrap();
        let mut candidate = propose(&root, "propose_edit_lines", &json!({
            "path":"main.txt","revision":digest(original),"start_line":1,"end_line":1,"new_text":"new"
        }).to_string()).unwrap();
        let info = crate::file_info(&path).unwrap();
        assert_eq!(editor_change(&root, &candidate, &info, original, false).unwrap(), "new\nsame\n");
        let changed = "other\nsame\n";
        assert!(editor_change(&root, &candidate, &info, changed, true).is_err());
        fs::write(&path, changed).unwrap();
        let known = HashMap::from([("main.txt".into(), HashSet::from([digest(changed)]))]);
        assert!(rebase_known_changes(&root, &mut candidate, &[], &known).is_err());
    }

    #[test]
    fn applies_separate_changes_to_one_file_in_sequence() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let path = root.join("main.txt");
        let original = "header\nfirst body line\nsecond body line\n";
        fs::write(&path, original).unwrap();
        let first = propose(
            &root,
            "propose_edit",
            &json!({
                "path":"main.txt", "old_text":"header", "new_text":"header\nextra line"
            })
            .to_string(),
        )
        .unwrap();
        let mut second = propose(
            &root,
            "propose_edit_lines",
            &json!({
                "path":"main.txt", "revision":digest(original), "start_line":3, "end_line":3,
                "new_text":"second body line updated"
            })
            .to_string(),
        )
        .unwrap();
        let mut overlapping = propose(&root, "propose_edit", &json!({
            "path":"main.txt", "old_text":"header\nfirst body line", "new_text":"conflicting changes"
        }).to_string()).unwrap();

        // タブに二件適用してもディスク上は元の版。競合と外部更新では適用を止める
        let info = crate::file_info(&path).unwrap();
        let editor = editor_change(&root, &first, &info, original, true).unwrap();
        let both = editor_change(&root, &second, &info, &editor, true).unwrap();
        assert_eq!(both, "header\nextra line\nfirst body line\nsecond body line updated\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert!(editor_change(&root, &second, &info, &both, true).is_err());
        assert!(editor_change(&root, &second, &info, &original.repeat(2), true).is_err());
        let manual = format!("manual\n{original}");
        assert!(editor_change(&root, &second, &info, &manual, false).is_err());
        assert!(editor_change(&root, &second, &info, "header\nextra second body line\n", true).is_err());
        assert!(editor_change(&root, &first, &info, &manual, false).unwrap().starts_with("manual\n"));
        apply(&root, &first, &[]).unwrap();
        assert!(editor_change(&root, &second, &info, &editor, true).is_err());
        assert!(rebase_known_changes(&root, &mut second, &[], &HashMap::new()).is_err());
        let approved = HashMap::from([("main.txt".into(), HashSet::from([first.result_revision]))]);
        assert!(rebase_known_changes(&root, &mut overlapping, &[], &approved).is_err());
        let dirty = [path.to_string_lossy().into_owned()];
        assert!(rebase_known_changes(&root, &mut second, &dirty, &approved).is_err());
        assert!(rebase_known_changes(&root, &mut second, &[], &approved).unwrap());

        // 履歴に保存した候補を読み直した場合も、適用済みの内容を重ねて書き込まない
        let mut reloaded: Proposal =
            serde_json::from_str(&serde_json::to_string(&second).unwrap()).unwrap();
        for _ in 0..2 {
            apply(&root, &reloaded, &[]).unwrap();
            assert!(!rebase_known_changes(&root, &mut reloaded, &[], &approved).unwrap());
        }
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "header\nextra line\nfirst body line\nsecond body line updated\n"
        );
    }

    /// 同一ファイルへの複数箇所の候補を、保存済みの旧形式からも照合できる
    #[test]
    fn rebases_existing_group_with_verifiable_original_text() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let path = root.join("main.txt");
        fs::write(&path, "one\ncenter\nthree\n").unwrap();
        let first = propose(
            &root,
            "propose_edit",
            r#"{"path":"main.txt","old_text":"center","new_text":"updated"}"#,
        )
        .unwrap();
        let mut group = propose(
            &root,
            "propose_edits",
            &json!({"edits":[
                {"path":"main.txt","old_text":"one","new_text":"ONE"},
                {"path":"main.txt","old_text":"three","new_text":"THREE"}
            ]})
            .to_string(),
        )
        .unwrap();
        group.files[0].replacements.clear();
        apply(&root, &first, &[]).unwrap();
        let approved = HashMap::from([("main.txt".into(), HashSet::from([first.result_revision]))]);
        assert!(rebase_known_changes(&root, &mut group, &[], &approved).unwrap());
        preflight(&root, &group.files[0], &[]).unwrap();
        apply(&root, &group.files[0], &[]).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "ONE\nupdated\nTHREE\n");
    }

    // 同じ原文の離れた箇所を置換し、新規作成を同じ候補に含めて適用する
    #[test]
    fn batch_combines_edits_and_creation_and_can_retry() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let original = root.join("main.rs");
        fs::write(&original, "first line\nmiddle\nlast line\n").unwrap();
        let args = json!({
            "edits": [
                {"path":"main.rs","old_text":"last line","new_text":"longer ending"},
                {"path":"main.rs","old_text":"first line","new_text":"start"}
            ],
            "creates": [{"path":"other.rs","content":"new\n"}]
        });
        let group = propose(&root, "propose_edits", &args.to_string()).unwrap();
        assert_eq!(group.paths(), vec!["main.rs", "other.rs"]);
        assert_eq!(
            fs::read_to_string(&original).unwrap(),
            "first line\nmiddle\nlast line\n"
        );
        let (saved, error) = apply_files(&root, &group, &[original.to_string_lossy().into_owned()]);
        assert!(saved.is_empty() && error.is_some());
        assert!(!root.join("other.rs").exists());

        // 提案後に作成先を別の処理が予約すると、保存前の全件照合で検出する
        let new_file = root.join("other.rs");
        fs::write(&new_file, "external\n").unwrap();
        let (saved, error) = apply_files(&root, &group, &[]);
        assert!(saved.is_empty() && error.is_some());
        assert_eq!(
            fs::read_to_string(&original).unwrap(),
            "first line\nmiddle\nlast line\n"
        );
        fs::remove_file(&new_file).unwrap();

        for _ in 0..2 {
            let (saved, error) = apply_files(&root, &group, &[]);
            assert_eq!(saved, [original.clone(), new_file.clone()]);
            assert!(error.is_none());
        }
        assert_eq!(
            fs::read_to_string(&original).unwrap(),
            "start\nmiddle\nlonger ending\n"
        );
        assert_eq!(fs::read_to_string(new_file).unwrap(), "new\n");
    }

    // 位置が重なる置換や、短すぎて対象が一意に定まらない置換を拒否する
    #[test]
    fn batch_rejects_ambiguous_or_overlapping_ranges() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        fs::write(root.join("main.rs"), "aaaa\nunique line\n").unwrap();
        for edits in [
            json!([{"path":"main.rs","old_text":"aaa","new_text":"bbb"}]),
            json!([
                {"path":"main.rs","old_text":"unique line","new_text":"changed"},
                {"path":"main.rs","old_text":"unique","new_text":"another"}
            ]),
        ] {
            let args = json!({"edits":edits});
            assert!(propose(&root, "propose_edits", &args.to_string()).is_err());
        }
    }

    /// propose_editの引数から単一ファイルの置換候補を作れることを確認する
    #[test]
    fn single_edit_uses_the_shared_review_and_apply_path() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let file = root.join("main.rs");
        fs::write(&file, "before\nkeep\n").unwrap();
        let arguments = json!({
            "path": "main.rs",
            "old_text": "before",
            "new_text": "after"
        });

        let proposal = propose(&root, "propose_edit", &arguments.to_string()).unwrap();

        assert_eq!(proposal.path, "main.rs");
        assert!(proposal.files.is_empty());
        assert_eq!(proposal.old_text, "before");
        assert_eq!(proposal.new_text, "after");
        assert_eq!(fs::read_to_string(&file).unwrap(), "before\nkeep\n");
        preflight(&root, &proposal, &[]).unwrap();
        apply(&root, &proposal, &[]).unwrap();
        assert_eq!(fs::read_to_string(file).unwrap(), "after\nkeep\n");
    }

    /// create_directoryが承認後にフォルダーを作る候補を作成する
    #[test]
    fn create_directory_creates_approved_folder_proposal() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let arguments = serde_json::json!({"path":"new-folder"}).to_string();

        let proposal = propose(&root, "create_directory", &arguments).unwrap();
        assert_eq!(proposal.path, "new-folder");
        assert!(proposal.directory);
        assert!(!proposal.applied);
        assert!(!root.join("new-folder").exists());
        apply(&root, &proposal, &[]).unwrap();
        assert!(root.join("new-folder").is_dir());
    }

    /// 読み取りと同じ先頭の ./ を使ってフォルダーとHTMLを提案し、承認後に適用できる
    #[test]
    fn accepts_leading_dot_for_change_proposals() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        assert_eq!(
            missing_parent(&root, "./demo/index.html").as_deref(),
            Some("demo")
        );
        let folder = propose(&root, "create_directory", r#"{"path":"./demo"}"#).unwrap();
        assert_eq!(folder.path, "demo");
        apply(&root, &folder, &[]).unwrap();

        let args = json!({"path":"./demo/index.html","content":"<p>test</p>"});
        let proposal = propose(&root, "propose_file", &args.to_string()).unwrap();
        assert_eq!(proposal.path, "demo/index.html");
        apply(&root, &proposal, &[]).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("demo/index.html")).unwrap(),
            "<p>test</p>"
        );

        let group = propose(
            &root,
            "propose_edits",
            &json!({"edits":[
                {"path":"./demo/index.html","old_text":"<p>","new_text":"<h1>"},
                {"path":"demo/index.html","old_text":"</p>","new_text":"</h1>"}
            ]})
            .to_string(),
        )
        .unwrap();
        assert_eq!(group.paths(), ["demo/index.html"]);
        preflight(&root, &group.files[0], &[]).unwrap();
        apply(&root, &group.files[0], &[]).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("demo/index.html")).unwrap(),
            "<h1>test</h1>"
        );

        for invalid in [
            "./",
            "./../escape.html",
            ".//escape.html",
            "./C:/escape.html",
        ] {
            assert!(normalize_relative(invalid).is_err(), "{invalid}");
        }
    }
}
