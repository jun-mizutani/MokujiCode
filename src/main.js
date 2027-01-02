// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-27
// 共通の画面を組み立て、編集・AI対話・設定の初期化と切り替えを行う

import { createAgent } from "./agent.js";
import { createEditor } from "./editor.js";
import { registerStaticLabels, resolveUiLocale, setUiLocale, uiLocale } from "./i18n.js";
import { bindSettings, preferences } from "./settings.js";
import { app, getElement, invoke, tauri } from "./workspace.js";

app.innerHTML = `
  <header class="toolbar">
    <div class="workspace-page-switch" role="group" aria-label="表示ページ">
      <button id="toggle-agent" type="button" aria-pressed="false">AI対話</button><button id="toggle-edit" type="button" aria-pressed="true">編集</button><button id="toggle-preview" type="button" aria-pressed="false">Markdownプレビュー</button>
    </div>
    <button id="agent-attach-code" type="button">選択コードをAIへ</button>
    <div class="insert-menu"><button id="insert-menu-toggle" type="button" aria-haspopup="menu" aria-expanded="false" title="編集モードで使える挿入項目">挿入 ▾</button>
      <div id="insert-menu-panel" class="insert-menu-panel hidden" role="menu">
        <button id="insert-current-date" type="button" role="menuitem">現在の日付</button>
        <button id="insert-current-time" type="button" role="menuitem">現在の時刻</button>
        <button id="insert-current-datetime" type="button" role="menuitem">日付と時刻</button>
        <button id="insert-two-line-block" type="button" role="menuitem">2行のテキストブロック…</button>
      </div>
    </div>
    <div id="zoom-controls" class="zoom-controls" role="group" aria-label="編集領域の表示倍率">
      <button id="zoom-in" type="button" aria-label="拡大" title="拡大（⌘+ / Ctrl+）">＋</button><button id="zoom-reset" type="button" title="表示倍率を100%に戻す（⌘0 / Ctrl+0）">100%</button><button id="zoom-out" type="button" aria-label="縮小" title="縮小（⌘− / Ctrl−）">−</button>
    </div>
    <span id="agent-input-budget"></span>
    <span id="agent-turn-count"></span>
    <span id="agent-live-usage"></span>
    <span class="toolbar-spacer"></span><button id="toggle-record">マクロ記録</button><button id="play-macro">再生</button>
    <button id="settings">設定</button>
  </header>
  <div class="tab-strip" id="tab-strip"></div>
  <main class="workspace" id="workspace">
    <aside class="sidebar" id="sidebar">
      <div class="side-switch"><button id="show-headings" class="selected">見出し</button><button id="show-files">ファイル</button></div>
      <section id="heading-panel" class="side-panel"></section>
      <section id="file-panel" class="side-panel hidden">
        <div class="directory-tools"><button id="parent-directory" title="親フォルダー">↑</button><button id="choose-directory">フォルダー</button><button id="refresh-directory">更新</button></div>
        <div class="folder-navigation"><button id="bookmark-folder" type="button" aria-label="現在のフォルダーをお気に入りへ登録" title="お気に入りへ登録">★</button><select id="folder-jump" aria-label="前のフォルダーまたはお気に入りへ移動"><option value="">移動先…</option></select></div>
        <div id="directory-name" class="directory-name"></div>
        <label class="sort-label">並び順 <select id="sort-mode"><option value="name">名前</option><option value="modified-new">更新日時（新しい順）</option><option value="modified-old">更新日時（古い順）</option><option value="size-large">サイズ（大きい順）</option><option value="size-small">サイズ（小さい順）</option></select></label>
        <div id="file-list" class="file-list"></div>
      </section>
    </aside>
    <div id="sidebar-resizer" class="sidebar-resizer" role="separator" aria-orientation="vertical" aria-label="左ペインの幅" aria-controls="sidebar editor-area" aria-valuemin="150" aria-valuemax="420" aria-valuenow="226" tabindex="0"></div>
    <section class="editor-area" id="editor-area">
      <div class="ruler-row" id="ruler-row"><div class="ruler-gutter"></div><div id="ruler" class="ruler"></div></div>
      <div id="edit-surface" class="edit-surface">
        <div id="line-numbers" class="line-numbers"></div>
        <div class="text-stack"><pre id="highlight" aria-hidden="true"></pre><textarea id="editor" spellcheck="false" wrap="soft" aria-label="ソース編集"></textarea></div>
      </div>
      <div id="preview-surface" class="preview-surface hidden"><article id="preview-content" class="markdown-body" tabindex="0" contenteditable="true" spellcheck="false" aria-readonly="true"></article></div>
    </section>
  </main>
  <main class="workspace hidden" id="agent-page">
    <aside class="sidebar agent-sidebar" id="agent-sidebar" aria-label="プロジェクトと対話">
      <div class="agent-sidebar-actions">
        <div class="agent-toolbar">
          <button id="agent-project" type="button" title="プロジェクトの作業フォルダーを選択">＋プロジェクト</button>
          <button id="agent-new-session" type="button" disabled>＋対話</button>
        </div>
        <button id="agent-run-limits" type="button" disabled>実行上限…</button>
        <button id="agent-change-folder" type="button" disabled>プロジェクトを変更…</button>
        <button id="agent-development" type="button" disabled>開発手順…</button>
        <div class="agent-toolbar">
          <button id="agent-hooks" type="button" disabled>Hooks…</button>
          <button id="agent-recheck" type="button" disabled>再検証…</button>
        </div>
        <button id="agent-verify" type="button" disabled>ビルド・実行・テスト…</button>
      </div>
      <nav id="agent-project-list" class="side-panel" aria-label="プロジェクトと対話の一覧"></nav>
      <section id="agent-server-panel" class="agent-server-panel" aria-labelledby="agent-server-heading">
        <h2 id="agent-server-heading">LLMサーバー</h2>
        <label>モデル <select id="agent-profile" disabled></select></label>
        <p id="agent-server-status"></p>
        <div class="agent-toolbar">
          <button id="agent-server-toggle" type="button" disabled>起動</button>
          <button id="agent-server-settings" type="button">サーバー設定…</button>
          <button id="agent-server-log" type="button">ログ</button>
        </div>
      </section>
    </aside>
    <div id="agent-sidebar-resizer" class="sidebar-resizer" role="separator" aria-orientation="vertical" aria-label="AI対話の左ペイン幅" aria-controls="agent-sidebar agent-chat-area" aria-valuemin="150" aria-valuemax="420" aria-valuenow="226" tabindex="0"></div>
    <section class="agent-page" id="agent-chat-area" aria-label="対話">
      <header class="agent-toolbar agent-chat-actions">
        <span id="agent-project-path"></span>
        <button id="agent-summary-notes" type="button" disabled>要約メモ</button>
        <button id="agent-changes" type="button" disabled>変更候補</button>
        <button id="agent-context" type="button" disabled>コンテキスト</button>
        <button id="agent-open-reply" type="button" disabled>回答を開く</button>
      </header>
    <section id="agent-transcript" class="agent-transcript" aria-label="対話履歴" aria-live="polite"></section>
    <form id="agent-form" class="agent-form">
      <div id="agent-attachment" class="agent-attachment hidden">
        <details><summary id="agent-attachment-label"></summary><pre id="agent-attachment-text"></pre></details>
        <button id="agent-remove-attachment" type="button">添付を外す</button>
      </div>
      <div id="agent-image-attachment" class="agent-attachment hidden">
        <img id="agent-image-preview" alt="">
        <span id="agent-image-name"></span>
        <button id="agent-remove-image" type="button">画像を外す</button>
      </div>
      <textarea id="agent-prompt" rows="4" aria-label="依頼" placeholder="プロジェクト内のファイルについて依頼する"></textarea>
      <div class="agent-toolbar agent-compose-actions">
        <button id="agent-attach-image" type="button">PNGを添付…</button>
        <label title="プロジェクト内のPython実行をこの依頼中に自動承認します"><input id="agent-auto-python" type="checkbox">Pythonを自動承認</label>
        <strong id="agent-git-target" class="agent-git-badge" hidden></strong>
        <span id="agent-status" role="status" data-activity="idle"></span>
        <button id="agent-stop" type="button" disabled>中断</button>
        <button id="agent-retry-context" type="button" hidden>要約して再試行</button>
        <button id="agent-send">送信</button>
      </div>
    </form>
    </section>
  </main>
  <div class="search-bar hidden" id="search-bar">
    <div class="search-row"><label for="search-input">検索</label><input id="search-input" type="search"><span id="search-count"></span><button id="search-prev">前へ</button><button id="search-next">次へ</button><button id="toggle-replace" aria-expanded="false">置換</button><button id="close-search">閉じる</button></div>
    <div id="replace-row" class="replace-row hidden"><label for="replace-input">置換後</label><input id="replace-input" type="text"><button id="replace-one">置換</button><button id="replace-all">すべて置換</button></div>
  </div>
  <footer class="status-bar" id="editor-status-bar"><span id="status-position">行 1/1 列 1 位置 1</span><span id="status-format">UTF-8 LF</span><span id="status-size">0 B</span><span id="status-folder"></span><span class="status-spacer"></span><span id="status-message"></span><button id="check-disk">更新を確認</button></footer>
  <dialog id="agent-summary-notes-dialog" class="agent-context-dialog" aria-labelledby="agent-summary-notes-heading">
    <form id="agent-summary-notes-form" method="dialog">
      <h2 id="agent-summary-notes-heading">要約メモ</h2>
      <label>対象の往復 <select id="agent-summary-turn" required></select></label>
      <label>要約メモ <select id="agent-summary-value">
        <option value="">すべて解除</option>
        <option value="important">重要</option>
        <option value="excluded">不要</option>
      </select></label>
      <small id="agent-summary-status" role="status"></small>
      <div class="dialog-actions">
        <button id="agent-summary-close" type="button">閉じる</button>
        <button id="agent-summary-save" type="submit">保存</button>
      </div>
    </form>
  </dialog>
  <dialog id="agent-context-dialog" class="agent-context-dialog">
    <form method="dialog">
      <h2>コンテキスト</h2>
      <details open>
        <summary>モデルへ送った生成リクエスト</summary>
        <select id="agent-context-request" aria-label="モデルへ送った生成リクエスト"></select>
        <p id="agent-context-request-stats" role="status"></p>
        <pre id="agent-context-request-body" tabindex="0"></pre>
      </details>
      <label>要約版 <select id="agent-context-version"></select></label>
      <p id="agent-context-description"></p>
      <pre id="agent-context-summary" tabindex="0"></pre>
      <details><summary>境界より後ろの会話原文</summary><pre id="agent-context-raw" tabindex="0"></pre></details>
      <label>要約境界 <select id="agent-context-boundary"></select></label>
      <p id="agent-context-status" role="status"></p>
      <div class="dialog-actions">
        <button id="agent-context-close">閉じる</button>
        <button id="agent-context-cancel" type="button" hidden>中断</button>
        <button id="agent-context-rebuild" type="button">原文から再要約…</button>
        <button id="agent-context-compact" type="button">今すぐ圧縮…</button>
        <button id="agent-context-restore" type="button">この要約を使用</button>
      </div>
    </form>
  </dialog>
  <dialog id="agent-limits-dialog" class="agent-profile-dialog">
    <form id="agent-limits-form">
      <h2>プロジェクトの実行上限</h2>
      <div class="settings-grid">
        <label>ツール往復（回） <input name="tool_rounds" type="number" min="1" max="200" required></label>
        <label>経過時間（秒） <input name="elapsed_seconds" type="number" min="1" max="14400" required></label>
        <label>累計入力上限（0で無制限） <input name="input_tokens" type="number" min="0" max="20000000" required></label>
        <label>同じ失敗の反復（回） <input name="repeated_failures" type="number" min="2" max="20" required></label>
      </div>
      <p id="agent-limits-status" role="status"></p>
      <div class="dialog-actions"><button type="button" id="agent-limits-close">キャンセル</button><button>保存</button></div>
    </form>
  </dialog>
  <dialog id="workflow-review" class="agent-context-dialog">
    <form>
      <h2>文書・コードを独立レビュー</h2>
      <p id="review-target"></p>
      <select id="review-kind"><option value="document">文書の評価</option><option value="code">コードのレビュー</option></select>
      <label>評価条件・仕様（任意）<textarea id="review-criteria" rows="4"></textarea></label>
      <p role="status" id="review-status"></p>
      <div class="dialog-actions"><button type="button" id="review-close">キャンセル</button><button id="review-start">レビューを開始</button></div>
    </form>
  </dialog>
  <dialog id="workflow-hooks" class="agent-context-dialog">
    <form method="dialog">
      <h2>プロジェクトのHooks</h2>
      <label><input type="checkbox" name="afterSave">保存後に行末空白と末尾改行を点検</label>
      <label><input type="checkbox" name="afterBuildFailure">再検証のビルド失敗時に最初の診断を記録</label>
      <label><input type="checkbox" name="afterTurn">依頼終了時に操作件数を記録</label>
      <div class="dialog-actions"><button value="cancel">キャンセル</button><button value="save">保存</button></div>
    </form>
  </dialog>
  <dialog id="workflow-save" class="agent-context-dialog">
    <form method="dialog">
      <h2>編集内容の保存</h2><p id="workflow-path"></p><pre id="workflow-content"></pre>
      <div class="dialog-actions"><button value="cancel" autofocus>保存を見送る</button><button value="save">今回の本文を保存</button></div>
    </form>
  </dialog>
  <dialog id="agent-verify-dialog" class="agent-context-dialog">
    <form id="agent-verify-form">
      <h2>ビルド・実行・テスト</h2>
      <label>用途 <select id="agent-verify-purpose"></select></label>
      <fieldset id="recheck-files" hidden><legend>保存する文書</legend><div id="recheck-options"></div></fieldset>
      <details id="recheck-log"><summary>再検証の履歴</summary><div id="recheck-items"></div></details>
      <pre id="agent-verify-plan"></pre>
      <p id="agent-verify-status" role="status"></p>
      <pre id="agent-verify-output" tabindex="0"></pre>
      <div class="dialog-actions">
        <button type="button" id="agent-verify-close">閉じる</button>
        <button type="button" id="agent-verify-cancel" disabled>中断</button>
        <button type="button" id="agent-verify-attach" disabled>結果を依頼に添える</button>
        <button id="agent-verify-run" type="submit">確認して実行</button>
      </div>
    </form>
  </dialog>
  <dialog id="agent-command-dialog" class="agent-context-dialog" aria-labelledby="agent-command-heading">
    <h2 id="agent-command-heading">AIによるコマンド実行を確認</h2>
    <p>実行ファイルと引数を確認してください。ネットワークを遮断し、書き込み先をプロジェクトと一時領域に制限します。ソースの変更や削除も可能です。</p>
    <p><span>実行ファイル</span>: <code id="agent-command-executable"></code></p>
    <p><span>作業場所</span>: <code id="agent-command-cwd"></code> · <span>時間上限</span>: <code id="agent-command-timeout"></code> <span>秒</span></p>
    <pre id="agent-command-argv" tabindex="0" dir="ltr"></pre>
    <div class="dialog-actions">
      <button type="button" id="agent-command-deny" autofocus>実行しない</button>
      <button type="button" id="agent-command-approve">今回だけ実行</button>
    </div>
  </dialog>
  <dialog id="agent-python-dialog" class="agent-context-dialog" aria-labelledby="agent-python-heading">
    <form id="agent-python-form">
      <h2 id="agent-python-heading">Python実行の確認</h2>
      <p>AIが提示したコードを確認し、承認すると隔離環境で実行します。ネットワーク通信は禁止し、書き込み先はプロジェクトと一時領域に限ります。</p>
      <p><span>作業場所</span>: <code id="agent-python-cwd"></code> · <span>時間上限</span>: <code id="agent-python-timeout"></code> <span>秒</span></p>
      <pre id="agent-python-code" tabindex="0"></pre>
      <label><input id="agent-python-approve-next" type="checkbox">この依頼中は以後のPython実行を自動承認</label>
      <div class="dialog-actions">
        <button type="button" id="agent-python-deny">実行しない</button>
        <button type="button" id="agent-python-approve">Pythonを実行</button>
      </div>
    </form>
  </dialog>
  <dialog id="agent-git-dialog" class="agent-context-dialog" aria-labelledby="agent-git-heading">
    <h2 id="agent-git-heading">Git操作の確認</h2>
    <strong id="agent-git-approval-target" class="agent-git-badge"></strong>
    <pre id="agent-git-preview" tabindex="0"></pre>
    <div class="dialog-actions">
      <button type="button" id="agent-git-deny">実行しない</button>
      <button type="button" id="agent-git-approve">今回だけ実行</button>
    </div>
  </dialog>
  <dialog id="agent-git-menu-dialog" class="agent-context-dialog" aria-labelledby="agent-git-menu-heading">
    <form method="dialog">
      <h2 id="agent-git-menu-heading"></h2>
      <pre id="agent-git-menu-output" tabindex="0"></pre>
      <label id="agent-git-menu-message-label" hidden><span id="agent-git-menu-message-caption">コミットメッセージ</span>
        <textarea id="agent-git-menu-message" rows="3"></textarea>
      </label>
      <label id="agent-git-menu-branch-label" hidden>
        <span id="agent-git-menu-branch-caption"></span>
        <input type="text" id="agent-git-menu-branch-name" spellcheck="false" autocomplete="off">
        <select id="agent-git-menu-branch-select" hidden></select>
      </label>
      <div class="dialog-actions">
        <button value="cancel">閉じる</button>
        <button value="first" id="agent-git-menu-first"></button>
        <button value="second" id="agent-git-menu-second" hidden></button>
        <button value="third" id="agent-git-menu-third" hidden></button>
      </div>
    </form>
  </dialog>
  <dialog id="agent-development-dialog" class="agent-profile-dialog">
    <form id="agent-development-form">
      <h2>プロジェクトの開発手順</h2>
      <p>登録した手順を次回のAI対話に添えます。実行ファイルを空欄にすると、その用途の登録を解除します。</p>
      <label>用途 <select id="agent-development-purpose"><option value="build">ビルド</option><option value="run">実行</option><option value="test">テスト</option></select></label>
      <div class="settings-grid">
        <label>実行ファイル <input id="agent-development-executable"></label>
        <label>引数（JSON配列） <textarea id="agent-development-args" rows="3"></textarea></label>
        <label>作業場所（プロジェクトからの相対パス） <input id="agent-development-cwd"></label>
        <label>時間上限（秒） <input id="agent-development-timeout" type="number" min="1" max="600"></label>
      </div>
      <p id="agent-development-status" role="status"></p>
      <div class="dialog-actions"><button type="button" id="agent-development-close">キャンセル</button><button>保存</button></div>
    </form>
  </dialog>
  <dialog id="agent-server-log-dialog" class="agent-context-dialog">
    <form method="dialog">
      <h2>llama-server ログ</h2>
      <pre id="agent-server-log-text" tabindex="0"></pre>
      <div class="dialog-actions"><button>閉じる</button></div>
    </form>
  </dialog>
  <dialog id="agent-profile-dialog" class="agent-profile-dialog agent-server-settings-dialog">
    <form id="agent-profile-form">
      <h2>サーバー設定</h2>
      <label>登録枠 <select id="agent-profile-slot"></select></label>
      <div class="agent-profile-grid">
        <label>コピー先の登録枠 <select id="agent-profile-copy-target"></select></label>
        <button id="agent-profile-copy" type="button">登録枠をコピー</button>
        <button id="agent-profile-delete" type="button">登録枠を消去</button>
      </div>
      <p>起動条件は登録枠に保存します。アプリから起動するには、llama-server とモデルのファイルを指定してください。</p>
      <div class="agent-profile-grid">
        <label>登録名 <input id="agent-profile-name" required maxlength="128"></label>
      </div>
      <fieldset>
        <legend>ファイルと作業場所</legend>
        <div class="agent-path-grid">
          <label>作業フォルダー <input id="agent-server-directory" name="working_directory"></label>
          <button type="button" data-server-path="agent-server-directory" aria-label="作業フォルダーを参照">参照…</button>
          <label>llama-server <input id="agent-server-executable" name="executable_path"></label>
          <button type="button" data-server-path="agent-server-executable" aria-label="llama-serverを参照">参照…</button>
          <label>モデル（GGUF） <input id="agent-server-model-path" name="model_path"></label>
          <button type="button" data-server-path="agent-server-model-path" aria-label="モデルを参照">参照…</button>
          <label>画像プロジェクター（GGUF） <input id="agent-server-mmproj" name="mmproj_path"></label>
          <button type="button" data-server-path="agent-server-mmproj" aria-label="画像プロジェクターを参照">参照…</button>
        </div>
        <div class="agent-profile-grid">
          <label>画像生成モデル（ComfyUI） <input name="image_checkpoint"></label>
          <label class="agent-server-option"><input name="multimodal" type="checkbox"> Multimodal</label>
        </div>
      </fieldset>
      <fieldset>
        <legend>待受とコンテキスト</legend>
        <div class="agent-profile-grid">
          <label>方式 <select id="agent-server-scheme"><option value="http">HTTP</option><option value="https">HTTPS</option></select></label>
          <label>ホストまたはIPアドレス <input id="agent-server-host" required maxlength="253" placeholder="127.0.0.1 または server.local"></label>
          <label>ポート <input id="agent-server-port" type="number" required min="1" max="65535"></label>
          <label>モデルの別名 <input id="agent-model" required maxlength="256"></label>
          <label>コンテキスト長（1 Ki = 1,024トークン） <select id="agent-context-length" required></select></label>
          <label>並列スロット数 <input id="agent-parallel-slots" type="number" required min="1" max="4294967295"></label>
        </div>
        <p id="agent-server-remote-note" class="agent-server-remote-note" hidden>外部サーバーまたはHTTPS接続先を使います。サーバーを起動して、接続先とファイアウォールを確認してください。</p>
      </fieldset>
      <fieldset>
        <legend>生成とKVキャッシュ</legend>
        <div class="agent-profile-grid">
          <label>1回の回答出力上限 <input id="agent-output-limit" type="number" required min="128" max="65536"></label>
          <label>temperature <input name="temperature" type="number" min="0" step="any" required></label>
          <label>top-k <input name="top_k" type="number" min="0" max="4294967295" required></label>
          <label>top-p <input name="top_p" type="number" min="0" max="1" step="any" required></label>
          <label>min-p <input name="min_p" type="number" min="0" max="1" step="any" required></label>
          <label>Kキャッシュ型 <input name="cache_type_k" required></label>
          <label>Vキャッシュ型 <input name="cache_type_v" required></label>
          <label class="agent-server-option"><input name="reasoning_enabled" type="checkbox"> Thinking予算を指定</label>
          <label>Thinking予算（トークン） <input name="reasoning_budget" type="number" min="-1" max="2147483647" required></label>
          <label class="agent-server-option"><input name="jinja" type="checkbox"> Jinjaチャットテンプレートを使う</label>
          <label class="agent-server-option"><input name="auto_start" type="checkbox"> アプリ起動時にサーバーを起動</label>
        </div>
        <p id="agent-profile-budget"></p>
      </fieldset>
      <label class="agent-server-option"><input name="custom_command_enabled" type="checkbox"> 起動コマンドを完全指定</label>
      <label class="agent-server-block">カスタムコマンド（1行目は実行ファイル、以降は1行につき1引数） <textarea name="custom_command" rows="6" spellcheck="false"></textarea></label>
      <p class="agent-server-block">完全指定時は入力した実行ファイルと引数をそのまま起動します。接続先と作業フォルダーは上の設定を使用します。</p>
      <label class="agent-server-block">追加引数（1行につき1引数） <textarea name="extra_args" rows="4"></textarea></label>
      <details class="agent-server-block">
        <summary>起動引数を確認</summary>
        <pre id="agent-server-argv" tabindex="0"></pre>
      </details>
      <p id="agent-profile-lock-notice"></p>
      <p id="agent-profile-status" role="status"></p>
      <div class="dialog-actions">
        <button id="agent-profile-close" type="button">閉じる</button>
        <button id="agent-profile-save" type="submit">この枠に保存</button>
      </div>
    </form>
  </dialog>
  <dialog id="agent-changes-dialog" class="agent-changes-dialog" aria-labelledby="agent-changes-heading">
    <h2 id="agent-changes-heading">変更候補の確認</h2>
    <label><input id="agent-auto-apply" type="checkbox">新しい候補を自動適用して保存</label>
    <label><input id="agent-continue-saving" type="checkbox">保存後も続ける（実験機能・最大4候補）</label>
    <label class="agent-change-list-label">変更候補 <select id="agent-change-selection" size="2" autofocus></select></label>
    <label id="agent-change-file-label" hidden>対象ファイル <select id="agent-change-file"></select></label>
    <div id="agent-change-preview" class="agent-change-preview">
      <section><h3>変更前</h3><pre id="agent-change-before" tabindex="0"></pre></section>
      <section><h3>変更後</h3><pre id="agent-change-after" tabindex="0"></pre></section>
    </div>
    <p id="agent-change-status" role="status"></p>
    <div class="dialog-actions">
      <button id="agent-change-delete" type="button">候補を削除…</button>
      <button id="agent-change-close" type="button">閉じる</button>
      <button id="agent-change-apply" type="button">適用して保存</button>
      <button id="agent-change-editor" type="button">適用</button>
      <button id="agent-change-apply-all" type="button">保留中のファイルを順に保存</button>
    </div>
  </dialog>
  <dialog id="agent-project-dialog" class="agent-context-dialog" aria-labelledby="agent-project-settings-heading">
    <form id="agent-project-form">
      <h2 id="agent-project-settings-heading">プロジェクト設定</h2>
      <div class="agent-project-setting-row">
        <label for="agent-project-name">プロジェクト名</label>
        <input id="agent-project-name" type="text" maxlength="100" required>
      </div>
      <div class="agent-project-setting-row">
        <label for="agent-project-root">作業フォルダー</label>
        <input id="agent-project-root" type="text" readonly>
        <button id="agent-project-choose-root" type="button">選択…</button>
      </div>
      <fieldset id="agent-project-references">
        <legend>読み取り専用の参照フォルダー</legend>
        <div id="agent-project-reference-list"></div>
        <button id="agent-project-add-reference" type="button">参照フォルダー＋</button>
      </fieldset>
      <fieldset id="agent-project-git-repositories">
        <legend>Gitリポジトリ</legend>
        <div id="agent-project-git-list"></div>
        <button id="agent-project-add-git" type="button">Gitリポジトリ＋</button>
      </fieldset>
      <div class="agent-project-setting-row" id="agent-project-session-actions">
        <label for="agent-project-session-select">対話</label>
        <select id="agent-project-session-select"></select>
        <button id="agent-project-delete-session" type="button">対話を削除…</button>
      </div>
      <div class="agent-toolbar">
        <button id="agent-project-archive" type="button">プロジェクトをアーカイブ…</button>
        <button id="agent-project-restore" type="button" hidden>プロジェクトを復元…</button>
        <button id="agent-project-delete" type="button">プロジェクトを削除…</button>
      </div>
      <small id="agent-project-dialog-status" role="status"></small>
      <div class="dialog-actions">
        <button id="agent-project-close" type="button">閉じる</button>
        <button id="agent-project-save" type="submit">保存</button>
      </div>
    </form>
  </dialog>
  <dialog id="agent-prompts-dialog" class="agent-context-dialog" aria-labelledby="agent-prompts-heading">
    <form id="agent-prompts-form">
      <h2 id="agent-prompts-heading">システムプロンプト</h2>
      <div class="agent-prompts-options">
        <label>用途 <select id="agent-prompt-kind">
          <option value="conversation">通常対話</option>
          <option value="compaction">コンテキスト圧縮</option>
          <option value="rebuild">再要約</option>
          <option value="review">独立レビュー</option>
        </select></label>
        <label>プロンプトの言語 <select id="agent-prompt-language">
          <option value="ja">日本語</option><option value="en">English</option>
        </select></label>
      </div>
      <label for="agent-prompt-text">プロンプト本文</label>
      <textarea id="agent-prompt-text" rows="16" spellcheck="false"></textarea>
      <small>モデルに送る版は画面の表示言語に従います。回答言語は別に設定できます。</small>
      <small id="agent-prompts-status" role="status"></small>
      <div class="dialog-actions">
        <button id="agent-prompt-reset" type="button">既定値に戻す</button>
        <button id="agent-prompt-close" type="button">閉じる</button>
        <button id="agent-prompt-save" type="submit">保存</button>
      </div>
    </form>
  </dialog>
  <dialog id="preferences-dialog"><form method="dialog" id="preferences-form"><h2>MokujiCode 設定</h2>
    <div class="settings-grid">
      <label>表示言語 <select id="pref-ui-language"><option value="system">システムに合わせる</option><option value="ja">日本語</option><option value="en">English</option></select></label>
      <label>モデルの回答言語 <select id="pref-reply-language"><option value="auto">依頼の言語に合わせる</option><option value="ja">日本語</option><option value="en">English</option></select></label>
    </div>
    <div class="settings-grid"><label><input id="pref-lines" type="checkbox"> 行番号を表示</label><label><input id="pref-ruler" type="checkbox"> 半角文字ルーラを表示</label>
      <label>見出し系列 <select id="pref-family"><option value="hash"># 系列</option><option value="asterisk">* 系列</option><option value="comments">// 系列</option></select></label>
      <label><input id="pref-functions" type="checkbox"> 関数定義を目次候補にする</label>
      <label><input id="pref-html-headings" type="checkbox"> HTML見出しを目次へ含める</label>
      <label><input id="pref-comments" type="checkbox"> コメント行を青く表示</label>
      <label>起動時のフォルダー <select id="pref-startup"><option value="home">ホーム</option><option value="desktop">デスクトップ</option><option value="documents">書類</option><option value="custom">選択したフォルダー</option></select></label>
      <button type="button" id="pref-choose-dir">起動フォルダーを選択</button>
    </div><label class="binding-label" for="pref-rules">追加目次ルール（1行に記号=レベル、例: TODO=3）</label>
    <textarea id="pref-rules" class="custom-rules" spellcheck="false"></textarea>
    <label class="binding-label">キーバインド（操作名=キー、複数キーはカンマ区切り）</label>
    <textarea id="pref-bindings" class="binding-editor" spellcheck="false"></textarea>
    <p class="settings-hint">例: showSearch=ctrl+f / キー割り当てはローカル設定に保存されます</p>
    <div class="dialog-actions"><button value="cancel">閉じる</button><button id="save-preferences" value="default">保存して適用</button></div>
  </form></dialog>
  <dialog id="insert-block-dialog" class="insert-block-dialog"><form method="dialog" id="insert-block-form">
    <h2>2行のテキストブロックを挿入</h2>
    <label>1行目 <input id="insert-block-line-1" type="text" autocomplete="off"></label>
    <label>2行目 <input id="insert-block-line-2" type="text" autocomplete="off"></label>
    <div class="dialog-actions"><button value="cancel">キャンセル</button><button id="insert-block-confirm" type="button">挿入</button></div>
  </form></dialog>`;

registerStaticLabels(app);
setUiLocale(resolveUiLocale(preferences.uiLanguage));
void invoke("set_ui_locale", { locale: uiLocale() }).catch(console.error);

const documents = createEditor(updateWorkspacePageButtons);
const agent = createAgent(documents, setAgentPage);
bindSettings({
  applyEditorPreferences: documents.applyPreferences,
  loadDirectory: documents.loadDirectory,
  refreshAgentLanguage: agent.refreshLanguage,
});

/// 編集とAI対話の画面を切り替え、現在の文書状態とズーム表示を同期する
function setAgentPage(visible) {
  app.classList.toggle("showing-agent", visible);
  getElement("agent-page").classList.toggle("hidden", !visible);
  getElement("workspace").classList.toggle("hidden", visible);
  getElement("tab-strip").classList.toggle("hidden", visible);
  getElement("editor-status-bar").classList.toggle("hidden", visible);
  if (visible) getElement("search-bar").classList.add("hidden");
  updateWorkspacePageButtons(Boolean(documents.activeTab()?.preview));
  documents.updateZoomControls();
  if (visible) agent.activate();
}

// ボタンとOSメニューで同じページ遷移を使い、表示中のページを強調する
function updateWorkspacePageButtons(preview) {
  const chatVisible = app.classList.contains("showing-agent");
  getElement("toggle-agent").setAttribute("aria-pressed", String(chatVisible));
  getElement("toggle-edit").setAttribute("aria-pressed", String(!chatVisible && !preview));
  getElement("toggle-preview").setAttribute("aria-pressed", String(!chatVisible && preview));
}

function selectWorkspacePage(page) {
  if (page === "chat") { setAgentPage(true); return; }
  if (page !== "edit" && page !== "markdown") return;
  setAgentPage(false);
  documents.setPreview(page === "markdown");
}

getElement("toggle-agent").addEventListener("click", () => selectWorkspacePage("chat"));
getElement("toggle-edit").addEventListener("click", () => selectWorkspacePage("edit"));
getElement("toggle-preview").addEventListener("click", () => selectWorkspacePage("markdown"));
// ファイルメニューでは同じタブと保存処理を使い、AI対話からは編集領域を表示する
void tauri.event.listen("workspace-file", ({ payload }) => {
  if (document.querySelector("dialog[open]")) return;
  if (app.classList.contains("showing-agent")) selectWorkspacePage("edit");
  switch (payload) {
    case "file-new": documents.createTab(); break;
    case "file-open": void documents.openFiles(); break;
    case "file-save": void documents.saveTab(); break;
    case "file-save-as": void documents.saveAs(); break;
  }
}).catch(console.error);
void tauri.event.listen("workspace-page", ({ payload }) => selectWorkspacePage(payload)).catch(console.error);

/// Finder等からWebViewへドロップされた複数ファイルを順にタブで開く
/// Tauriのネイティブdropイベントだけを使い、Web標準drag dataの文字列パスに依存しない
async function registerFileDrop() {
  await tauri.webview.getCurrentWebview().onDragDropEvent(({ payload }) => {
    if (payload.type !== "drop" || !payload.paths.length) return;
    // WryはWindowsでは物理座標、macOSとGTKでは論理座標を返す
    const scale = navigator.userAgent.includes("Windows") ? window.devicePixelRatio : 1;
    const target = document.elementFromPoint(payload.position.x / scale, payload.position.y / scale);
    if (target?.closest("#agent-form")) {
      void agent.receivePromptDrop(payload.paths);
    } else {
      if (app.classList.contains("showing-agent")) selectWorkspacePage("edit");
      void documents.openFiles(payload.paths);
    }
  });
}

// 通常起動ではAI対話を表示し、保存済みのプロジェクトと対話の復元を始める
selectWorkspacePage("chat");
void documents.start(registerFileDrop);
