// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-27
// プロジェクト内のパス、読取ツール、編集欄から渡された本文を扱う

use super::agent_project::project;
use crate::agent_prompts::PromptLanguage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_READ: u64 = 64 * 1024;
const MAX_SCAN: u64 = 32 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub struct SelectedCode {
    path: String,
    start_line: u32,
    end_line: u32,
    content: String,
    editor_modified: bool,
}

impl SelectedCode {
    /// エディタで選んだ行とその時点の状態を、本文をエスケープせずモデル用に表示する
    pub(super) fn context_text(&self) -> String {
        let source = if self.editor_modified {
            "未保存の編集内容"
        } else {
            "保存済みの編集内容"
        };
        format!(
            "{}:{}–{} ({source})\n{}",
            self.path, self.start_line, self.end_line, self.content
        )
    }

    /// 本文を送る前に容量と行の情報を確かめる
    pub(super) fn validate(&self, root: &Path) -> Result<(), String> {
        if self.content.is_empty()
            || self.content.len() > 8192
            || self.content.contains('\0')
            || self.start_line == 0
            || self.end_line < self.start_line
            || !tool_path(root, &self.path)?.is_file()
        {
            return Err("プロジェクト内のファイルから8 KiB以内のコードを選択してください".into());
        }
        Ok(())
    }
}

/// 編集欄の選択を検査し、ディスク上の絶対パスをモデルに送る相対パスへ変換する
#[tauri::command]
pub fn agent_select_code(
    app: tauri::AppHandle,
    project_path: String,
    file_path: String,
    start_line: u32,
    end_line: u32,
    content: String,
    editor_modified: bool,
) -> Result<SelectedCode, String> {
    let (root, _) = project(&app, &project_path)?;
    let file = Path::new(&file_path)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let relative = file
        .strip_prefix(&root)
        .map_err(|_| "選択コードは現在のプロジェクト内のファイルに限ります")?;
    let path = relative
        .components()
        .map(|part| {
            part.as_os_str()
                .to_str()
                .ok_or("ファイル名がUTF-8ではありません")
        })
        .collect::<Result<Vec<_>, _>>()?
        .join("/");
    let selected = SelectedCode {
        path,
        start_line,
        end_line,
        content,
        editor_modified,
    };
    selected.validate(&root)?;
    Ok(selected)
}

pub(crate) use crate::agent_search::tool_path;


/// 調査と変更候補の作成に使うツールをモデルに公開する
#[cfg(any(test, feature = "harness-bench"))]
pub(super) fn tool_definitions(language: PromptLanguage) -> Value {
    project_tools(language, false)
}

/// 開発手順を登録したプロジェクトで隔離実行できる場合だけコマンドを追加する
pub(super) fn project_tools(language: PromptLanguage, commands: bool) -> Value {
    // 通常対話の言語で説明だけを切り替え、ツール名・引数・列挙値を共通にする
    let text = |ja: &'static str, en: &'static str| match language {
        PromptLanguage::Ja => ja,
        PromptLanguage::En => en,
    };
    let mut tools = json!([
      {"type":"function","function":{"name":"list_files",
        "description":text("指定フォルダー直下の名前を最大200件返す。ドットで始まる名前は一覧から除外。truncated が true なら一覧は一部。", "List up to 200 names directly inside the folder, excluding dot-prefixed names. A true truncated flag means the list is partial."),
        "parameters":{"type":"object","properties":{
          "path":{"type":"string","description":text("root からの相対フォルダーパス。直下は「.」を指定。", "Folder relative to root. Use . for the root itself.")} },"required":["path"]}}},
      {"type":"function","function":{"name":"search_files",
        "description":text("保存済みファイルの内容を検索し、一致したパス、行番号、該当箇所を返す。検索対象は1ファイル最大2 MiB。結果は最大1,000行、合計64 KiB。", "Search saved files up to 2 MiB each. Return matching paths, line numbers and excerpts (up to 1,000 matching lines or 64 KiB)."),
        "parameters":{"type":"object","properties":{
          "query":{"type":"string","description":text("空白以外を含む検索語。UTF-8 で最大512バイト。", "Search term containing non-whitespace text, up to 512 UTF-8 bytes.")},
          "path":{"type":"string","description":text("root からの相対ファイルパスまたは相対フォルダーパス。全体は「.」を指定。", "File or folder relative to root. Use . for the entire root.")},
          "regex":{"type":"boolean","description":text("省略時は文字列検索。true で正規表現検索。", "Defaults to literal matching. Set true for a regular expression.")} },"required":["query","path"]}}},
      {"type":"function","function":{"name":"file_info",
        "description":text("最大32 MiB の UTF-8 ファイルについて、行数とバイト数を返す。", "Return line and byte counts for a UTF-8 file up to 32 MiB."),
        "parameters":{"type":"object","properties":{
          "source":{"type":"string","enum":["disk","editor"],"description":text("省略時は disk（保存版）。作業プロジェクトに未保存の編集がある場合だけ editor を指定できる。", "Defaults to disk. Use editor only for unsaved edits in the working project.")},
          "path":{"type":"string","description":text("root からの相対ファイルパス。", "File path relative to root.")} },"required":["path"]}}},
      {"type":"function","function":{"name":"read_file",
        "description":text("UTF-8 本文を最大64 KiB 返す。全文の場合は両方の行番号を省略。行範囲を読む場合は両方を指定し、対象ファイルは最大32 MiB。", "Return up to 64 KiB of UTF-8 text. Omit both line numbers for the whole file. For a range, supply both numbers. File limit for ranges is 32 MiB."),
        "parameters":{"type":"object","properties":{
          "source":{"type":"string","enum":["disk","editor"],"description":text("省略時は disk（保存版）。作業プロジェクトに未保存の編集がある場合だけ editor を指定できる。", "Defaults to disk. Use editor only for unsaved edits in the working project.")},
          "path":{"type":"string","description":text("root からの相対ファイルパス。", "File path relative to root.")},
          "start_line":{"type":"integer","minimum":1,"description":text("開始行。先頭は1行目。", "First line, numbered from 1.")},
          "end_line":{"type":"integer","minimum":1,"description":text("終了行。この行を含む。開始行以上を指定。", "Last line, inclusive. Must be at least start_line.")} },"required":["path"]}}},
      {"type":"function","function":{"name":"propose_file",
        "description":text("未使用のパスに新規ファイルの作成候補を作る。親フォルダー不足時は next_tool と next_arguments を返す。", "Propose a new file at an unused path. A missing parent returns next_tool and next_arguments."),
        "parameters":{"type":"object","properties":{
          "path":{"type":"string","description":text("作業プロジェクトからの相対パス。", "Path relative to the working project.")},
          "content":{"type":"string","description":text("新規ファイルの全文。UTF-8 で最大256 KiB。先頭の BOM と本文中の NUL は不可。", "Complete UTF-8 file contents up to 256 KiB. Exclude a leading BOM and any NUL bytes.")} },"required":["path","content"]}}},
      {"type":"function","function":{"name":"create_directory",
        "description":text("一階層分のフォルダー作成候補を作る。pending は適用待ち。applied または already_exists で次の階層に進める。", "Propose one directory level. Wait for application when pending. Proceed after applied or already_exists."),
        "parameters":{"type":"object","properties":{
          "path":{"type":"string","description":text("作業プロジェクトからの相対フォルダーパス。", "Folder relative to the working project.")} },"required":["path"]}}},
      {"type":"function","function":{"name":"propose_edit",
        "description":text("保存版の一箇所を完全一致で置き換える候補を作る。変更箇所は置換前後それぞれ最大64 KiB。ファイルは変更前後それぞれ最大256 KiB。", "Propose one exact replacement in the saved version. Each side is limited to 64 KiB. File limit before and after editing is 256 KiB."),
        "parameters":{"type":"object","properties":{
          "path":{"type":"string","description":text("作業プロジェクトからの相対パス。", "Path relative to the working project.")},
          "old_text":{"type":"string","description":text("変更前の本文に一度だけ現れる空でない文字列。空白・改行も一致させる。", "Nonempty text occurring exactly once in the original, including spaces and line breaks.")},
          "new_text":{"type":"string","description":text("置換後の本文。空文字列は削除。追記時は残す部分も含める。", "Replacement text. An empty string deletes the selection. When appending, include the text to keep.")} },"required":["path","old_text","new_text"]}}},
      {"type":"function","function":{"name":"propose_edit_lines",
        "description":text("指定した版の行全体を置き換える候補を作る。変更箇所は置換前後それぞれ最大64 KiB。ファイルは変更前後それぞれ最大256 KiB。", "Propose replacing complete lines in the specified revision. Each side is limited to 64 KiB. File limit before and after editing is 256 KiB."),
        "parameters":{"type":"object","properties":{
          "path":{"type":"string","description":text("作業プロジェクトからの相対パス。", "Path relative to the working project.")},
          "revision":{"type":"string","description":text("同じファイルの対象行を read_file で読んだときの disk 版の revision。", "Revision returned by read_file for the target lines of this file on disk.")},
          "start_line":{"type":"integer","minimum":1,"description":text("開始行。先頭は1行目。", "First line, numbered from 1.")},
          "end_line":{"type":"integer","minimum":1,"description":text("終了行。この行を含む。開始行以上かつ最終行以下を指定。", "Last line, inclusive. Must be between start_line and the last line of the file.")},
          "new_text":{"type":"string","description":text("置換後の本文。空文字列は削除。追記時は残す部分も含める。", "Replacement text. An empty string deletes the selection. When appending, include the text to keep.")} },"required":["path","revision","start_line","end_line","new_text"]}}},
      {"type":"function","function":{"name":"propose_edits",
        "description":text("関連する文字列置換と新規作成を一つの候補にまとめる。edits と creates は合計1〜16件。片方の配列だけでも指定可能。変更箇所は置換前後それぞれ最大64 KiB。ファイルは変更前後それぞれ最大256 KiB。引数の JSON は最大256 KiB。", "Group related replacements and new files in one proposal. Supply 1–16 operations across edits and creates, including either array alone. Each side of a replacement is limited to 64 KiB. File limit before and after editing is 256 KiB. Limit the JSON arguments to 256 KiB."),
        "parameters":{"type":"object","properties":{
          "edits":{"type":"array","items":{"type":"object","properties":{"path":{"type":"string","description":text("作業プロジェクトからの相対パス。", "Path relative to the working project.")},"old_text":{"type":"string","description":text("変更前の本文に一度だけ現れる空でない文字列。空白・改行も一致させる。", "Nonempty text occurring exactly once in the original, including spaces and line breaks.")},"new_text":{"type":"string","description":text("置換後の本文。空文字列は削除。追記時は残す部分も含める。", "Replacement text. An empty string deletes the selection. When appending, include the text to keep.")}},"required":["path","old_text","new_text"]},"description":text("同じファイルの各置換は同じ保存版に対して指定し、範囲を重ねずに並べる。", "For each file, match all replacements against the same saved version and keep their ranges disjoint.")},
          "creates":{"type":"array","items":{"type":"object","properties":{"path":{"type":"string","description":text("作業プロジェクトからの相対パス。", "Path relative to the working project.")},"content":{"type":"string","description":text("新規ファイルの全文。UTF-8 で最大256 KiB。先頭の BOM と本文中の NUL は不可。", "Complete UTF-8 file contents up to 256 KiB. Exclude a leading BOM and any NUL bytes.")}},"required":["path","content"]},"description":text("それぞれ異なる未使用パスへの新規作成。", "New files at distinct unused paths.")} }}}},
      {"type":"function","function":{"name":"search_history",
        "description":text("現在の対話に保存された依頼、回答、Thinking、ツール記録を検索し、上位8ターンまでの turn_id、状態、要約メモ、抜粋を返す。", "Search saved requests, answers, Thinking and tool records in this chat. Return turn_id, state, summary notes and excerpts for up to 8 top matches."),
        "parameters":{"type":"object","properties":{
          "query":{"type":"string","maxLength":256,"description":text("空白以外を含む検索語。", "Search term containing non-whitespace text.")} },"required":["query"]}}},
      {"type":"function","function":{"name":"plan_artifacts",
        "description":text("作成・編集するファイルを今回の依頼の進捗管理に登録する。結果の tracked は計画の登録完了を表す。", "Register files to create or edit for progress tracking on this request. A tracked result confirms registration of the plan."),
        "parameters":{"type":"object","properties":{
          "paths":{"type":"array","minItems":1,"maxItems":32,"items":{"type":"string"},"description":text("成果物ごとの作業プロジェクトからの相対ファイルパス。", "Paths of deliverables relative to the working project.")} },"required":["paths"],"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_branches",
        "description":text("現在のブランチとローカルブランチの一覧を返す。", "List the current branch and all local branches."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")} },"required":[],"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_create_branch",
        "description":text("承認後、現在の HEAD からローカルブランチを作る。作業中のブランチは維持する。", "After approval, create a local branch at the current HEAD and keep the current branch checked out."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")},
          "branch":{"type":"string","description":text("作成する新しいブランチ名。", "Name of the new branch.")} },"required":["branch"],"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_switch_branch",
        "description":text("承認後、ステージと作業ツリーがクリーンな状態で指定のローカルブランチに切り替える。", "After approval, switch to an existing local branch with a clean index and working tree."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")},
          "branch":{"type":"string","description":text("切り替え先の既存ローカルブランチ名。", "Existing local branch to switch to.")} },"required":["branch"],"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_merge",
        "description":text("承認後、ステージと作業ツリーがクリーンな状態で、指定ブランチを現在のブランチに取り込む。競合時はマージを中止する。", "After approval, merge the specified local branch into the current branch with a clean index and working tree. Stop on conflicts."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")},
          "branch":{"type":"string","description":text("取り込み元の既存ローカルブランチ名。", "Existing local branch to merge from.")} },"required":["branch"],"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_status",
        "description":text("現在のブランチ、ステージ済み・未ステージの変更、未追跡項目を返す。", "Return the current branch, staged and unstaged changes, and untracked entries."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")} },"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_diff",
        "description":text("選んだリポジトリの差分を返す。", "Show the diff for the selected repository."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")},
          "path":{"type":"string","description":text("選んだリポジトリからの相対パス。省略時は全体。", "Path relative to the selected repository. Omit for the entire repository.")},
          "staged":{"type":"boolean","description":text("省略時または false は作業ツリーとステージの差分。true はコミット予定の差分。", "False or omitted compares the working tree with the index. True shows the changes staged for commit.")} },"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_log",
        "description":text("新しい順にコミット ID、日付、件名を返す。", "Return commit IDs, dates and subjects, newest first."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")},
          "path":{"type":"string","description":text("選んだリポジトリからの相対パス。省略時は全体。", "Path relative to the selected repository. Omit for the entire repository.")},
          "limit":{"type":"integer","minimum":1,"maximum":50,"description":text("最大取得件数。省略時は15件。", "Maximum number of commits. Defaults to 15.")} },"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_show",
        "description":text("指定コミットの説明と差分を返す。", "Show the message and diff of a commit."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")},
          "commit":{"type":"string","description":text("git_log が返したコミット ID。", "Commit ID returned by git_log.")},
          "path":{"type":"string","description":text("選んだリポジトリからの相対パス。省略時は全体。", "Path relative to the selected repository. Omit for the entire repository.")} },"required":["commit"],"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_init",
        "description":text("承認後、選択したフォルダーを Git リポジトリとして初期化する。 .gitignore は通常のファイル操作で扱う。", "After approval, initialize the selected folder as a Git repository. Use the file tools for .gitignore."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")} },"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_stage",
        "description":text("承認後、指定した保存済みファイルをステージに追加する。指定外のステージ済み変更は維持する。", "After approval, stage the specified saved files, preserving other staged changes."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")},
          "paths":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":32,"description":text("選んだリポジトリからの相対ファイルパス。重複を除いて指定。", "Distinct file paths relative to the selected repository.")} },"required":["paths"],"additionalProperties":false}}},
      {"type":"function","function":{"name":"git_commit",
        "description":text("ステージ済みの差分全体を表示し、承認後にその全体を1件のコミットとして記録する。ステージへの追加は別操作。", "Show all staged changes and commit them together after approval. Staging is a separate operation."),
        "parameters":{"type":"object","properties":{
          "repository":{"type":"string","description":text("リポジトリの登録名。project は作業プロジェクト直下。候補が複数なら必須。", "Registered repository alias. Use project for the working project root. Required when multiple repositories are available.")},
          "message":{"type":"string","description":text("空白以外を含むコミットメッセージ。UTF-8 で最大4,096バイト。", "Commit message containing non-whitespace text, up to 4,096 UTF-8 bytes.")} },"required":["message"],"additionalProperties":false}}},
      {"type":"function","function":{"name":"restore_history",
        "description":text("指定した過去の1ターンから依頼、回答、Thinking、ツール記録、候補の状態を取得する。長い記録は一部を返す。", "Retrieve the request, answer, Thinking, tool records and proposal states for one prior turn. Long records may be partial."),
        "parameters":{"type":"object","properties":{
          "turn_id":{"type":"string","description":text("search_history が返した turn_id を文字列のまま指定。", "Pass the turn_id string returned by search_history unchanged.")} },"required":["turn_id"]}}}
    ]);
    if commands {
        tools.as_array_mut().unwrap().push(json!({
          "type":"function","function":{"name":"run_command",
          "description":text("登録した開発手順を参考にビルドやテストを要求する。毎回利用者の承認後、ネットワークを遮断した隔離環境で実行し、終了状態と出力を返す。", "Request a build or test using the registered steps as guidance. Each invocation requires user approval and returns status and output from an offline sandbox."),
          "parameters":{"type":"object","properties":{
            "argv":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":64,"description":text("先頭に実行ファイル名、続けて引数を一つずつ指定。各8 KiB、合計32 KiBまで。", "Executable followed by separate arguments. Up to 8 KiB each and 32 KiB total.")},
            "cwd":{"type":"string","description":text("プロジェクト内の相対フォルダー。直下は .", "Relative directory in project. Use . for root.")},
            "timeout_seconds":{"type":"integer","minimum":1,"maximum":600}
          },"required":["argv","cwd","timeout_seconds"],"additionalProperties":false}}
        }));
    }
    if crate::agent_verify::python_available() {
        tools.as_array_mut().expect("tool definitions are an array").push(json!(
      {"type":"function","function":{"name":"run_python",
        "description":text("OS がネットワーク接続を遮断した隔離環境で Python 3 コードを実行する。書き込み先は作業プロジェクトと実行用一時領域。承認方法はアプリの設定に従う。", "Run Python 3 in an OS sandbox with networking disabled. Writes are limited to the working project and scratch space. Application settings govern approval."),
        "parameters":{"type":"object","properties":{
          "code":{"type":"string","description":text("実行する Python 3 コード。UTF-8 で最大32 KiB。", "Python 3 code to execute, up to 32 KiB in UTF-8.")},
          "cwd":{"type":"string","description":text("作業プロジェクト内の既存フォルダーの相対パス。直下は「.」を指定。", "Existing folder relative to the working project. Use . for the project root.")},
          "timeout_seconds":{"type":"integer","minimum":1,"maximum":600,"description":text("実行時間の上限（秒）。", "Execution time limit in seconds.")} },"required":["code","cwd","timeout_seconds"]}}}
        ));
    }
    for tool in tools
        .as_array_mut()
        .expect("tool definitions are an array")
        .iter_mut()
        .take(4)
    {
        tool["function"]["parameters"]["properties"]["root"] = json!({
            "type":"string", "description":text("省略時は project。参照フォルダーは登録名で指定。", "Defaults to project. For a reference folder, use its registered alias.")
        });
    }
    for tool in tools.as_array_mut().expect("tool definitions are an array") {
        if matches!(tool["function"]["name"].as_str(),Some("run_python"|"run_command")) {
            let fields:serde_json::Map<_,_> = ["check_id","scope","target","hypothesis","method","expected","remaining"].into_iter()
                .map(|k|(k.to_string(),json!({"type":"string","maxLength":160}))).collect();
            tool["function"]["parameters"]["properties"]["verification"]=json!({"type":"object","properties":fields,"additionalProperties":false,
                "description":text("scope: implementation（保存物を直接確認）/ design（独立した計算）。検証目的・仮説・方法・期待結果・残る条件。再検証では新しい条件を明記。","scope: implementation (inspect/run saved target) or design (separate calculation). Target, hypothesis, method, expected outcome and remaining uncertainty. State the new condition on recheck.")});
        }
        if super::agent_run::intent::supported(tool["function"]["name"].as_str().unwrap_or("")) {
            let fields = &mut tool["function"]["parameters"]["properties"];
            fields["request_mode"] = json!({"type":"string","enum":["implement", "correct", "resume", "staged", "syntax_repair", "proposal_only"]});
            fields["issue_id"] = json!({"type":"string","description":text("同じ不具合の訂正だけに既存IDを指定","Existing ID only for the same defect")});
            fields["turns_back"] = json!({"type":"integer","minimum":1,"maximum":3});
        }
        if matches!(tool["function"]["name"].as_str(),
            Some("propose_file" | "propose_edit" | "propose_edit_lines" | "propose_edits")) {
            tool["function"]["parameters"]["properties"]["work_note"] =
                crate::agent_work_note::WorkNote::schema(language);
        }
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 翻訳しても引数と公開順を保ち、入れ子の説明も同じ言語にする
    #[test]
    fn schemas_match_across_languages() {
        fn strip(v: &mut Value) {
            match v {
                Value::Object(o) => {
                    o.remove("description");
                    o.values_mut().for_each(strip);
                }
                Value::Array(a) => a.iter_mut().for_each(strip),
                _ => {}
            }
        }
        let mut ja = project_tools(PromptLanguage::Ja, true);
        let mut en = project_tools(PromptLanguage::En, true);
        assert!(en.to_string().is_ascii() || en.to_string().chars().all(|c| c.is_ascii() || c == '–'));
        for tools in [&mut ja, &mut en] {
            let batch = &tools[8]["function"];
            assert!(batch["description"].as_str().unwrap().contains("16"));
            assert!(batch["parameters"]["properties"]["creates"]["items"]["properties"]["content"]["description"].is_string());
            strip(tools);
        }
        assert_eq!(ja, en);
    }

    /// 編集・フォルダー操作の所定のツール名がモデルに公開されることを確認する
    #[test]
    fn exposes_canonical_change_tool_names() {
        let tools = tool_definitions(PromptLanguage::Ja);
        let names = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap())
            .collect::<Vec<_>>();

        for tool in tools.as_array().unwrap() {
            let function = &tool["function"];
            let schema = &function["parameters"];
            let change = matches!(function["name"].as_str(),Some("propose_file"|"propose_edit"|"propose_edit_lines"|"propose_edits"));
            assert_eq!(schema["properties"]["work_note"].is_object(),change);
            assert!(!schema["required"].as_array().is_some_and(|keys| keys.contains(&json!("work_note"))));
        }
        assert!(names.contains(&"create_directory"));
        assert!(names.contains(&"propose_edit"));
    }

    // ルートの別名で開いた本文を保持し、ルート配下のリンクや外部ファイルは除外する
    #[cfg(unix)]
    #[test]
    fn resolves_snapshot_from_project_alias() {
        use std::os::unix::fs::symlink;

        let folder = tempfile::tempdir().unwrap();
        let parent = folder.path().canonicalize().unwrap();
        let root = parent.join("project");
        fs::create_dir(&root).unwrap();
        let file = root.join("sample.rs");
        fs::write(&file, "disk").unwrap();
        let alias = parent.join("project-alias");
        symlink(&root, &alias).unwrap();
        symlink(&root, root.join("nested-link")).unwrap();
        let outside = parent.join("other.rs");
        fs::write(&outside, "outside").unwrap();
        assert_eq!(
            resolve_snapshot_path(&root, &alias.join("sample.rs")),
            Some(file.clone())
        );
        assert_eq!(resolve_snapshot_path(&root, &file), Some(file));
        assert_eq!(
            resolve_snapshot_path(&root, &alias.join("nested-link/sample.rs")),
            None
        );
        assert_eq!(resolve_snapshot_path(&root, &outside), None);
    }
}

/// エディタから受け取った未保存の本文とファイルパス
#[derive(Deserialize)]
pub struct EditorSnapshot {
    pub(super) expected: Option<crate::FileInfo>,
    pub(super) path: PathBuf,
    pub(super) content: String,
}

/// 送信開始時点の編集バッファを、容量と有効なパスで絞り込む
pub(super) fn prepare_snapshots(
    root: &Path,
    snapshots: Vec<EditorSnapshot>,
) -> Vec<EditorSnapshot> {
    snapshots
        .into_iter()
        .take(32)
        .filter_map(|mut snapshot| {
            if snapshot.content.len() > 256 * 1024 {
                return None;
            }
            snapshot.path = resolve_snapshot_path(root, &snapshot.path)?;
            Some(snapshot)
        })
        .collect()
}

/// プロジェクトのルートまでの表記揺れを吸収し、ルートより下はツールと同じ規則で検査する
pub(super) fn resolve_snapshot_path(root: &Path, path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let relative = match path.strip_prefix(root) {
        Ok(relative) => relative,
        Err(_) => {
            // macOSの /tmp など、ルートまでの別名で開いたファイルを正規ルートに対応付ける
            let alias = path
                .ancestors()
                .skip(1)
                .filter(|ancestor| {
                    ancestor
                        .canonicalize()
                        .is_ok_and(|canonical| canonical == root)
                })
                .last()?;
            path.strip_prefix(alias).ok()?
        }
    };
    let target = tool_path(root, relative.to_str()?).ok()?;
    target.is_file().then_some(target)
}

/// 読み取り時に送信開始時点の編集本文とディスクを切り替え、取得元を返す
pub(super) fn read_tool(
    root: &Path,
    name: &str,
    arguments: &str,
    snapshots: &[EditorSnapshot],
) -> Result<Value, String> {
    let value: Value = serde_json::from_str(arguments).map_err(|e| e.to_string())?;
    let relative = value["path"].as_str().ok_or("pathを指定してください")?;
    let target = tool_path(root, relative)?;
    match name {
        "list_files" if target.is_dir() => {
            let entries = fs::read_dir(target).map_err(|e| e.to_string())?;
            let mut names = Vec::new();
            let mut truncated = false;
            for (index, entry) in entries.take(201).enumerate() {
                if index == 200 {
                    truncated = true;
                    break;
                }
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with('.') {
                    names.push(name);
                }
            }
            names.sort();
            Ok(json!({"path":relative,"entries":names,"truncated":truncated}))
        }
        "read_file" | "file_info" if target.is_file() => {
            let range = match (value.get("start_line"), value.get("end_line")) {
                (None, None) => None,
                (Some(start), Some(end)) if name == "read_file" => {
                    let start = start
                        .as_u64()
                        .filter(|n| *n > 0)
                        .ok_or("開始行は1以上を指定してください")?;
                    let end = end
                        .as_u64()
                        .filter(|n| *n >= start)
                        .ok_or("終了行は開始行以上を指定してください")?;
                    Some((start, end))
                }
                _ => return Err("開始行と終了行を両方指定してください".into()),
            };
            let limit = if name == "file_info" || range.is_some() {
                MAX_SCAN
            } else {
                MAX_READ
            };
            let edited = snapshots.iter().find(|snapshot| snapshot.path == target);
            let source = match value.get("source").and_then(Value::as_str) {
                None | Some("disk") => "disk",
                Some("editor") if edited.is_some() => "editor",
                Some("editor") => {
                    return Err(
                        "対象の未保存編集がありません。source: diskで読み直してください".into(),
                    )
                }
                _ => return Err("sourceはdiskまたはeditorを指定してください".into()),
            };
            let mut bytes = Vec::new();
            if let Some(snapshot) = edited.filter(|_| source == "editor") {
                bytes.extend_from_slice(snapshot.content.as_bytes());
            } else {
                fs::File::open(target)
                    .map_err(|e| e.to_string())?
                    .take(limit + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
            }
            if bytes.len() as u64 > limit {
                return Err(if limit == MAX_READ {
                    "64 KiBを超えています。file_infoで行数を取得し、行範囲を指定してください"
                } else {
                    "ファイルが走査上限の32 MiBを超えています"
                }
                .into());
            }
            if bytes.contains(&0) {
                return Err("UTF-8テキストを指定してください".into());
            }
            let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
            let digest = format!("{:x}", Sha256::digest(&bytes));
            let revision = if source == "editor" {
                format!("editor:{digest}")
            } else {
                digest
            };
            let line_count = (text.bytes().filter(|byte| *byte == b'\n').count() + 1) as u64;
            if name == "file_info" {
                return Ok(
                    json!({"path":relative,"source":source,"editor_available":edited.is_some(),"line_count":line_count,"byte_count":bytes.len(),"revision":revision}),
                );
            }
            if let Some((start, end)) = range {
                if start > line_count {
                    return Err("開始行がファイルの末尾を超えています".into());
                }
                let end = end.min(line_count);
                let mut content = String::new();
                for line in text
                    .split_inclusive('\n')
                    .skip((start - 1) as usize)
                    .take((end - start + 1) as usize)
                {
                    if content.len() + line.len() > MAX_READ as usize {
                        return Err("選んだ行の本文は64 KiB以下にしてください".into());
                    }
                    content.push_str(line);
                }
                return Ok(
                    json!({"path":relative,"source":source,"editor_available":edited.is_some(),"start_line":start,"end_line":end,"line_count":line_count,
                    "reached_end_of_file":end == line_count,"revision":revision,"content":content}),
                );
            }
            Ok(
                json!({"path":relative,"source":source,"editor_available":edited.is_some(),"content":text,"line_count":line_count,"revision":revision}),
            )
        }
        _ => Err("ツールまたは対象の種類を確認してください".into()),
    }
}
