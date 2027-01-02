// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-27
// AI対話・プロジェクト・モデル・変更候補・コンテキストの画面を管理する

import { t, uiLocale } from "./i18n.js";
import { bindSidebarResizer } from "./editor.js";
import { preferences, savePreferences } from "./settings.js";
import { app, basename, confirmAction, displayError, getElement, invoke, open, setLocalizedStatus, setMessage, tauri } from "./workspace.js";

/// 展開するまで表とJSONの生成を遅らせ、長い履歴の再表示を軽くする
function performanceView(metrics) {
  const label = (ja, en) => uiLocale() === "en" ? en : ja;
  const node = (tag, text) => {
    const element = document.createElement(tag);
    if (text != null) element.textContent = text;
    return element;
  };
  const count = n => Number.isFinite(n) ? n.toLocaleString(uiLocale()) : "—";
  const time = ms => !Number.isFinite(ms) ? "—" : ms < 1000 ? ms.toFixed(0) + " ms" : (ms / 1000).toFixed(2) + " s";
  const generations = metrics.generations ?? [];
  const details = node("details");
  details.className = "agent-input-history agent-metrics";
  details.append(node("summary", t("性能計測の詳細") + label(" · 生成 ", " · Generations ") + generations.length));
  details.addEventListener("toggle", () => {
    if (!details.open || details.childElementCount > 1) return;
    const summary = [label("依頼判定 ", "Request classification ") + time(metrics.intent_ms)];
    if (metrics.first_save_ms != null) summary.push(label("初回保存まで ", "First save after ") + time(metrics.first_save_ms));
    if (metrics.approval_wait_ms) summary.push(label("承認待ち ", "Approval wait ") + time(metrics.approval_wait_ms));
    details.append(node("p", summary.join(" · ")));
    // サーバーの未報告値と実測のゼロを区別し、狭い画面では表だけを横スクロールする
    function table(headers, rows) {
      if (!rows.length) return;
      const wrap = node("div"), grid = node("table");
      const header = grid.createTHead().insertRow();
      for (const title of headers) header.append(node("th", title));
      const body = grid.createTBody();
      for (const cells of rows) {
        const row = body.insertRow();
        for (const value of cells) row.insertCell().textContent = value;
      }
      wrap.append(grid);
      details.append(wrap);
    }
    table(label(["生成","入力","再利用","新規計算","入力処理","出力生成","所要時間","終了理由"],
      ["Run","Input","Cached","New","Prefill","Decode","Elapsed","Finish"]), generations.map((g,i) => {
      const timing = g.stream?.timings;
      const reason = g.stream?.finish_reason ?? (g.stream?.interrupted ? "interrupted" : null);
      const finish = new Map([["stop",label("終了","Stop")],["length",label("生成上限","Output limit")],
        ["tool_calls",label("ツール要求","Tool call")],["interrupted",label("中断","Interrupted")]]);
      return [String(i+1) + (g.retry ? label(" 再試行"," Retry") : ""), count(g.input_tokens),
        count(timing?.cache_n), count(timing?.prompt_n), time(timing?.prompt_ms), time(timing?.predicted_ms),
        time(g.elapsed_ms), finish.get(reason) ?? reason ?? "—"];
    }));
    details.append(node("small", label("入力・再利用・新規計算はトークン数。— は記録なし", "Input, cached and new are token counts. — means unavailable.")));
    table(label(["ツール","結果","承認待ち","所要時間"],["Tool","Result","Approval wait","Elapsed"]),
      (metrics.tools ?? []).map(tool => [tool.name, tool.deferred ? label("保留","Deferred") :
        tool.reused ? label("再利用","Reused") : tool.success ? label("成功","Success") : label("失敗","Failed"),
        time(tool.approval_wait_ms),time(tool.elapsed_ms)]));
    const raw = node("details");
    raw.append(node("summary",label("元の記録（JSON）","Raw data (JSON)")));
    raw.addEventListener("toggle", () => {
      if (raw.open && raw.childElementCount === 1) raw.append(node("pre",JSON.stringify(metrics,null,2)));
    });
    details.append(raw);
  });
  return details;
}

/// AI対話を初期化し、文書の操作はエディタの公開機能を通して行う
export function createAgent(documents, setAgentPage) {
  // AI対話の入力・表示を管理し、保存とモデル通信はRustの専用コマンドへ渡す
  let agentProjectPath = "";
  let agentSessionID = null;
  let archivedProjects = new Set();
  let agentSessionIDs = [];
  let agentSessionTitles = new Map();
  const agentDrafts = new Map();
  const agentPromptHistories = new Map();
  let promptHistoryOffset = 0;
  let promptHistoryDraft = "";

  let agentSelection = null;
  let agentImage = null;
  let agentImageLoading = false;
  let agentProfiles = null;
  let managedServerState = null;
  let managedServerStatus = null;
  let serverChanging = false;
  let serverPolling = false;
  let agentProfileSaving = false;
  let agentBusy = false;
  let agentApplying = false;
  let agentRequestID = null;
  let agentRequestSequence = 0;
  let agentStopping = false;
  let agentProposals = [];
  let agentTurns = [];
  let modelRequests = [];
  let modelRequestView = 0;
  let agentRestoringContext = false;
  const viewedAgentProposals = new Set();
  const agentPage = getElement("agent-page");
  const agentPrompt = getElement("agent-prompt");
  const agentStatus = getElement("agent-status");
  const gitTargets = new Map();
  const gitTargetBadge = getElement("agent-git-target");
  const agentProjectList = getElement("agent-project-list");
  bindSidebarResizer(agentPage, getElement("agent-sidebar-resizer"), "agentSidebarWidth", (error) =>
    setLocalizedStatus(agentStatus, "左ペイン幅を保存できません: {error}", { error }));
  let restoreAgentProjectOnOpen = true;

  /// AI対話を開いたときに入力欄へフォーカスし、最初の一回だけ保存済みの対話を復元する
  function activate() {
    agentPrompt.focus();
    if (restoreAgentProjectOnOpen) {
      restoreAgentProjectOnOpen = false;
      if (!agentProjectPath && preferences.lastAgentProject) {
        void selectAgentProject(preferences.lastAgentProject, preferences.lastAgentSession);
      }
    }
  }

  /// 表示言語の切り替えを対話履歴、変更候補とサーバー状態に反映する
  function refreshLanguage() {
    showAgentTurnCount(agentBusy ? 1 : 0);
    if (agentBusy && getElement("agent-changes-dialog").open) populateAgentChanges();
    if (agentBusy && getElement("agent-context-dialog").open) refreshContextVersions(getElement("agent-context-version").value);
    void refreshManagedServer();
    renderAgentAttachment();
    updateAgentChangesButton();
    renderAgentProjects();
    if (!agentBusy && agentProjectPath) showAgentHistory(agentTurns);
    updateAgentControls();
  }

  /// 選択範囲へファイルパスを挿入し、前後の依頼文とパスが連結しないよう区切る
  function insertPromptPaths(paths) {
    const { selectionStart, selectionEnd, value } = agentPrompt;
    const prefix = selectionStart > 0 && !/\s/.test(value[selectionStart - 1]) ? " " : "";
    const suffix = selectionEnd < value.length && !/\s/.test(value[selectionEnd]) ? " " : "";
    const pathText = paths.map((path) => {
      if (!/\s/.test(path)) return path;
      if (!path.includes("`")) return "`" + path + "`";
      return path.includes('"') ? path : '"' + path + '"';
    }).join("\n");
    agentPrompt.focus();
    agentPrompt.setRangeText(prefix + pathText + suffix, selectionStart, selectionEnd, "end");
    agentPrompt.dispatchEvent(new Event("input", { bubbles: true }));
  }

  /// ネイティブのドロップではPNGを添付し、ほかのファイルは従来どおりパスを挿入する
  async function receivePromptDrop(paths) {
    if (agentBusy || agentApplying) return;
    const images = paths.filter((path) => /\.png$/i.test(path));
    const otherPaths = paths.filter((path) => !/\.png$/i.test(path));
    if (otherPaths.length) insertPromptPaths(otherPaths);
    if (images.length > 1) {
      setLocalizedStatus(agentStatus, "PNG画像は1回に1枚添付できます");
    } else if (images.length) {
      await attachPng(images[0]);
    }
  }

  /// 選択したPNGがWebViewでも表示できることを確認し、現在の対話の下書きに加える
  async function attachPng(path) {
    if (agentBusy || agentApplying || agentImageLoading) return;
    if (agentSessionID === null) {
      setLocalizedStatus(agentStatus, "PNG画像を添付する対話を選んでください");
      return;
    }
    const project = agentProjectPath;
    const session = agentSessionID;
    agentImageLoading = true;
    updateAgentControls();
    try {
      const image = await invoke("agent_attach_png", { path });
      const preview = new Image();
      preview.src = image.data_url;
      await preview.decode().catch(() => { throw new Error("有効なPNG画像を選んでください"); });
      if (agentProjectPath !== project || agentSessionID !== session) return;
      agentImage = image;
      setLocalizedStatus(agentStatus, "PNG画像を添付しました");
      agentPrompt.focus();
    } catch (error) {
      if (agentProjectPath === project && agentSessionID === session) {
        agentStatus.textContent = displayError(error);
      }
    } finally {
      agentImageLoading = false;
      updateAgentControls();
    }
  }

  // 行番号と出所を表示し、添付本文を送信前に開いて確かめられるようにする
  function selectedCodeLabel(selection) {
    const modified = selection.editor_modified ? " · " + t("未保存の編集") : "";
    return t("{path} · {start}〜{end}行", {
      path: selection.path, start: selection.start_line, end: selection.end_line,
    }) + modified;
  }

  function renderAgentAttachment() {
    getElement("agent-attachment").classList.toggle("hidden", !agentSelection);
    getElement("agent-attachment-label").textContent = agentSelection ? selectedCodeLabel(agentSelection) : "";
    getElement("agent-attachment-text").textContent = agentSelection?.content ?? "";
    getElement("agent-remove-attachment").disabled = agentBusy;
    getElement("agent-image-attachment").classList.toggle("hidden", !agentImage);
    getElement("agent-image-name").textContent = agentImage?.name ?? "";
    const preview = getElement("agent-image-preview");
    if (agentImage && preview.getAttribute("src") !== agentImage.data_url) preview.src = agentImage.data_url;
    if (!agentImage) preview.removeAttribute("src");
    getElement("agent-remove-image").disabled = agentBusy || agentApplying || agentImageLoading;
  }

  getElement("agent-attach-image").addEventListener("click", async () => {
    const project = agentProjectPath;
    const session = agentSessionID;
    try {
      const path = await open({ multiple: false, title: t("PNG画像を選択"), filters: [{ name: "PNG", extensions: ["png"] }] });
      if (typeof path === "string" && agentProjectPath === project && agentSessionID === session) await attachPng(path);
    } catch (error) {
      agentStatus.textContent = displayError(error);
    }
  });
  getElement("agent-remove-image").addEventListener("click", () => {
    agentImage = null;
    renderAgentAttachment();
  });

  // HTTPのループバック接続先だけを、アプリ管理サーバーの起動対象として判定する
  function canStartManagedServer(endpoint) {
    try {
      const url = new URL(endpoint);
      const host = url.hostname.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "");
      return url.protocol === "http:"
        && (host === "localhost" || host.endsWith(".localhost") || host === "::1" || /^127(?:\.\d{1,3}){3}$/.test(host));
    } catch {
      return false;
    }
  }

  // 選択中の接続先を読み、起動ボタンを外部サーバーへ誤って使えないようにする
  function selectedEndpointIsLocal() {
    const profile = agentProfiles?.profiles[agentProfiles?.selected];
    return Boolean(profile && canStartManagedServer(profile.endpoint));
  }

  async function attachSelectedCode() {
    if (agentBusy || agentApplying) return;
    const selection = documents.selectedCode();
    if (!selection || !agentPage.classList.contains("hidden")) {
      const message = t("プロジェクトのファイルを編集で開き、添付するコードを選択してください");
      if (agentPage.classList.contains("hidden")) setMessage(message);
      else agentStatus.textContent = message;
      return;
    }
    if (!agentProjectPath) {
      setAgentPage(true);
      setLocalizedStatus(agentStatus, "先にAI対話でプロジェクトのフォルダーを選んでください");
      return;
    }
    agentBusy = true;
    updateAgentControls();
    try {
      agentSelection = await invoke("agent_select_code", {
        projectPath: agentProjectPath, ...selection,
      });
      setAgentPage(true);
      setLocalizedStatus(agentStatus, "コードを添付しました");
    } catch (error) {
      setMessage(displayError(error));
    } finally {
      agentBusy = false;
      updateAgentControls();
    }
  }

  getElement("agent-attach-code").addEventListener("click", () => void attachSelectedCode());
  getElement("agent-remove-attachment").addEventListener("click", () => {
    if (agentBusy) return;
    agentSelection = null;
    renderAgentAttachment();
  });
  void tauri.event.listen("agent-select-code", () => void attachSelectedCode()).catch(console.error);

  // モデルの本文はテキストとして扱い、Thinkingを回答の上に折りたたんで表示する
  function createAgentTurn(prompt, imageName) {
    const article = document.createElement("article");
    const request = document.createElement("h3");
    request.textContent = imageName ? prompt + "\n" + t("添付画像: {name}", { name: imageName }) : prompt;
    const details = document.createElement("details");
    details.hidden = true;
    const summary = document.createElement("summary");
    summary.textContent = t("推論");
    const thinking = document.createElement("p");
    details.append(summary, thinking);
    const answer = document.createElement("p");
    answer.className = "agent-turn-answer";
    const tools = document.createElement("ul");
    tools.className = "agent-turn-tools";
    const answerHeading = document.createElement("h4");
    answerHeading.className = "agent-turn-answer-heading";
    answerHeading.textContent = t("回答");
    article.append(request, tools, details, answerHeading, answer);
    return { article, details, thinking, answer, tools };
  }

  // 生成上限と回復経過を、回答やモデルの作業メッセージとは別に表示する
  function appendOutputLimit(view, text) {
    const note = document.createElement("small");
    note.className = "agent-input-history";
    note.textContent = text;
    view.article.insertBefore(note, view.details);
  }

  // モデルが要求したツールを、受信中と保存後で同じ形式にする
  function appendToolRequest(list, name, args) {
    const row = document.createElement("li");
    row.textContent = t("ツール: {name}", { name: args ? name + "(" + args + ")" : name });
    list.append(row);
  }

  /// 作業本文をツール一覧の一項目として表示し、改行と受信順を保つ
  function appendWorkMessage(list, text) {
    const row = document.createElement("li");
    row.className = "agent-work-message";
    const label = document.createElement("strong");
    label.textContent = t("作業メッセージ");
    const body = document.createElement("p");
    body.textContent = text;
    row.append(label, body);
    list.append(row);
  }

  function scrollAgentTranscript(transcript) {
    transcript.scrollTop = transcript.scrollHeight;
  }

  // 実際の送信本文をサーバーで数えた値と、一回あたりの入力上限を表示する
  function showInputBudget(tokens, limit) {
    const field = getElement("agent-input-budget");
    if (Number.isInteger(tokens) && Number.isInteger(limit)) {
      setLocalizedStatus(field, "入力: {tokens}（上限 {limit} tokens）", {
        tokens: tokens.toLocaleString(uiLocale()), limit: limit.toLocaleString(uiLocale()),
      });
    } else field.textContent = "";
  }

  // AI対話のターンは利用者の依頼を単位とし、ツール往復と区別する
  function showAgentTurnCount(pending = 0) {
    getElement("agent-turn-count").textContent = agentProjectPath
      ? t("{count}ターン", { count: (agentTurns.length + pending).toLocaleString(uiLocale()) }) : "";
  }

  function showAgentHistory(turns, lastThinkingOpen = false) {
    agentTurns = turns;
    getElement("agent-open-reply").disabled = !latestAgentReply();
    const firstPrompt = turns[0]?.prompt;
    if (firstPrompt && agentSessionTitles.get(agentSessionID) !== firstPrompt) {
      agentSessionTitles.set(agentSessionID, firstPrompt);
      getElement("agent-project-path").textContent = projectName(agentProjectPath) + " / " + sessionTitle(agentSessionID);
      renderAgentProjects();
    }
    showAgentTurnCount();
    if (getElement("agent-context-dialog").open) refreshContextVersions(getElement("agent-context-version").value);
    getElement("agent-context").disabled = !agentProjectPath || agentSessionID === null;
    const latest = turns.at(-1);
    const normal = modelRequests.find((request) => request.kind === "normal");
    showInputBudget(normal?.input_tokens, latest?.input_limit);
    agentProposals = turns.flatMap((turn) => turn.proposals ?? []).reverse();
    updateAgentChangesButton();
    const transcript = getElement("agent-transcript");
    transcript.replaceChildren();
    const first = Math.max(0, turns.length - 40);
    transcript.append(...turns.slice(first).map((turn, offset) => renderSavedAgentTurn(turn, first + offset, lastThinkingOpen)));
    prependAgentHistoryButton(transcript, first);
    scrollAgentTranscript(transcript);
    if (getElement("agent-changes-dialog").open) populateAgentChanges();
  }

  // 最初は末尾40往復だけを描画し、過去の往復はスクロール位置を保って追加する
  function prependAgentHistoryButton(transcript, first) {
    if (!first) return;
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = t("以前の対話を表示（残り{count}往復）", { count: first });
    button.addEventListener("click", () => {
      const next = Math.max(0, first - 40);
      const firstVisible = button.nextElementSibling;
      const top = firstVisible.getBoundingClientRect().top;
      button.replaceWith(...agentTurns.slice(next, first).map((turn, offset) => renderSavedAgentTurn(turn, next + offset)));
      prependAgentHistoryButton(transcript, next);
      transcript.scrollTop += firstVisible.getBoundingClientRect().top - top;
    });
    transcript.prepend(button);
  }

  // 画面と「回答を開く」でだけ作業報告とモデル本文を並べる
  function displayedReply(turn) {
    return [turn.application_report, turn.answer].filter(Boolean).join("\n\n");
  }

  function renderSavedAgentTurn(turn, index, lastThinkingOpen = false) {
    const view = createAgentTurn(turn.prompt, turn.image_name);
    view.details.open = index === agentTurns.length - 1 && lastThinkingOpen;
    view.thinking.textContent = turn.thinking ?? "";
    view.details.hidden = !turn.thinking;
    view.answer.textContent = displayedReply(turn);
    for (const report of turn.hook_reports ?? []) {
      const line = document.createElement("div");
      line.className = "agent-hook-line";
      line.textContent = "Hook · " + hookText(report);
      view.article.append(line);
    }
    if (turn.selection) {
      const details = document.createElement("details");
      const summary = document.createElement("summary");
      summary.textContent = selectedCodeLabel(turn.selection);
      const code = document.createElement("pre");
      code.textContent = turn.selection.content;
      details.append(summary, code);
      view.article.insertBefore(details, view.details);
    }
    if (Number.isInteger(turn.resumed_from)) {
      const origin = document.createElement("small");
      origin.className = "agent-input-history";
      origin.textContent = t("第{count}往復の依頼を再開", { count: turn.resumed_from + 1 });
      view.article.append(origin);
    }
    if (turn.artifact_status?.length) {
      const progress = document.createElement("details");
      const heading = document.createElement("summary");
      const labels = { needs_proposal: "候補待ち", pending_review: "確認待ち", applied: "適用済み", exists: "確認済み" };
      const remaining = turn.artifact_status.filter((item) =>
        item.state === "needs_proposal" || item.state === "pending_review").length;
      heading.textContent = t("成果物の進捗 · 残り {count}件", { count: remaining });
      const files = document.createElement("ul");
      for (const item of turn.artifact_status) {
        const row = document.createElement("li");
        row.textContent = item.path + " · " + t(labels[item.state] ?? item.state);
        files.append(row);
      }
      progress.className = "agent-input-history";
      progress.append(heading, files);
      view.article.append(progress);
    }
    if (turn.error) {
      const error = document.createElement("p");
      error.className = "agent-error";
      error.textContent = displayError(turn.error);
      view.article.append(error);
    }
    if (turn.input_counts?.length) {
      const budget = document.createElement("small");
      budget.className = "agent-input-history";
      const counts = turn.input_counts.map((tokens) => tokens.toLocaleString()).join(" → ");
      budget.textContent = t("送信前を含む入力計数: {tokens}（通常上限 {limit} tokens）", { tokens: counts, limit: turn.input_limit.toLocaleString(uiLocale()) });
      view.article.append(budget);
    }
    for (const note of turn.run_usage?.output_limit_notes ?? []) appendOutputLimit(view, note);
    if (turn.run_usage) {
      const { tool_rounds, elapsed_seconds, limits } = turn.run_usage;
      const usage = document.createElement("small");
      usage.className = "agent-input-history";
      usage.textContent = t("ツール往復 {rounds} · 経過 {elapsed}", { rounds: tool_rounds + "/" + limits.tool_rounds,
        elapsed: elapsed_seconds + "s/" + limits.elapsed_seconds + "s" });
      const wait = turn.run_usage.metrics?.approval_wait_ms;
      if (wait >= 1000) usage.textContent += (uiLocale() === "en" ? " · Approval wait " : " · 承認待ち ") + Math.floor(wait / 1000) + "s";
      view.article.append(usage);
      if (turn.run_usage.metrics) {
        view.article.append(performanceView(turn.run_usage.metrics));
      }
    }
    const records = turn.tool_records ?? [];
    const workMessages = turn.work_messages ?? [];
    if (workMessages.length) {
      const tools = turn.tools ?? [];
      // 詳細記録は末尾のツールだけでも、要求名の全一覧から作業本文の位置を復元できる
      const recordOffset = Math.max(0, tools.length - records.length);
      let messageIndex = 0;
      for (const [index, name] of tools.entries()) {
        while (workMessages[messageIndex]?.before_tool === index) {
          appendWorkMessage(view.tools, workMessages[messageIndex++].text);
        }
        const record = records[index - recordOffset];
        appendToolRequest(view.tools, name, record?.display_arguments ?? record?.arguments ?? "");
      }
      for (const message of workMessages.slice(messageIndex)) appendWorkMessage(view.tools, message.text);
    } else if (records.length) {
      for (const record of records) {
        appendToolRequest(view.tools, record.name, record.display_arguments ?? record.arguments);
      }
    } else {
      for (const name of turn.tools ?? []) appendToolRequest(view.tools, name, "");
    }
    const label = document.createElement("label");
    label.textContent = t("要約メモ") + " ";
    const note = document.createElement("select");
    note.className = "agent-summary-note";
    note.dataset.turnIndex = String(index);
    note.add(new Option(t("指定なし"), ""));
    note.add(new Option(t("重要"), "important"));
    note.add(new Option(t("不要"), "excluded"));
    note.value = turn.summary_note ?? "";
    note.disabled = agentBusy || agentApplying;
    view.article.dataset.turnIndex = String(index);
    view.article.dataset.summaryNote = note.value;
    label.append(note);
    view.article.append(label);
    return view.article;
  }

  /// 選択中の対話で、本文のある最新の回答を取得する
  function latestAgentReply() {
    const latest = agentTurns.findLast(turn => turn.application_report || turn.answer?.trim());
    return latest && displayedReply(latest);
  }

  /// 回答をディスクに保存せず、既存のMarkdownプレビューで表示する
  function openAgentReply() {
    const answer = latestAgentReply();
    if (!answer) return;
    setAgentPage(false);
    documents.openReply(answer);
  }

  getElement("agent-open-reply").addEventListener("click", openAgentReply);

  function managedServerRunning() {
    return managedServerState === "ready" || managedServerState === "loading";
  }

  function updateAgentControls() {
    getElement("agent-project").disabled = agentBusy || agentApplying;
    for (const row of agentProjectList.querySelectorAll("button")) {
      row.disabled = agentBusy || agentApplying;
    }
    getElement("agent-new-session").disabled = agentBusy || agentApplying || !agentProjectPath;
    getElement("agent-change-folder").disabled = agentBusy || agentApplying || !(agentProjectPath || preferences.lastAgentProject);
    const cannotSubmit = agentBusy || agentApplying || agentProfileSaving || agentImageLoading
      || !agentProjectPath || agentSessionID === null || !agentProfiles?.profiles[agentProfiles?.selected];
    getElement("agent-send").disabled = cannotSubmit || !agentPrompt.value.trim();
    getElement("agent-attach-image").disabled = agentBusy || agentApplying || agentImageLoading || agentSessionID === null;
    const serverOwned = managedServerRunning();
    getElement("agent-profile").disabled = agentBusy || agentApplying || agentProfileSaving || serverOwned || serverChanging || !agentProfiles;
    getElement("agent-server-settings").disabled = agentApplying || agentProfileSaving || serverChanging;
    updateProfileSaveAvailability();
    const serverToggle = getElement("agent-server-toggle");
    serverToggle.textContent = serverOwned ? t("停止") : t("起動");
    serverToggle.disabled = agentBusy || agentApplying || agentProfileSaving || serverChanging || managedServerState === null
      || (!serverOwned && (!agentProfiles?.profiles[agentProfiles?.selected] || !selectedEndpointIsLocal()))
      || Boolean(document.querySelector("dialog[open]"));
    if (managedServerState === "loading" || serverChanging) getElement("agent-send").disabled = true;
    const retryContext = getElement("agent-retry-context");
    const last = agentTurns.at(-1);
    retryContext.hidden = !(last?.error && last.input_limit && last.input_counts?.some(n => n > last.input_limit)
      && last.run_usage?.metrics?.generations?.length === 0 && !last.image_name && !last.selection
      && !agentPrompt.value && !agentImage && !agentSelection && !agentBusy);
    retryContext.disabled = cannotSubmit || managedServerState === "loading" || serverChanging;
    getElement("agent-stop").disabled = !agentRequestID || agentStopping;
    getElement("agent-summary-notes").disabled = !agentTurns.length;
    getElement("agent-summary-save").disabled = agentBusy || agentApplying;
    agentStatus.dataset.activity = agentRequestID ? "active"
      : agentStatus.textContent === t("送信できます") ? "ready" : "idle";
    updateAgentChangesButton();
    for (const id of ["agent-development", "agent-run-limits", "agent-verify", "agent-hooks", "agent-recheck"]) {
      getElement(id).disabled = !agentProjectPath || agentBusy || agentApplying;
    }
    renderAgentProposal();
    renderAgentAttachment();
    for (const note of document.querySelectorAll(".agent-summary-note")) {
      note.disabled = agentBusy || agentApplying;
    }
    renderContextVersion();

  }

  const summaryDialog = getElement("agent-summary-notes-dialog");
  const summaryTurn = getElement("agent-summary-turn");
  const summaryValue = getElement("agent-summary-value");
  const summaryStatus = getElement("agent-summary-status");

  // 保存したメモを対象の往復にだけ反映し、ツール結果や選択中のテキストを描画し直さない
  async function saveSummaryNote(index, note, reportError) {
    const turn = agentTurns[index];
    if (!turn || agentBusy || agentApplying) return false;
    agentBusy = true;
    updateAgentControls();
    try {
      await invoke("agent_set_summary_note", {
        projectPath: agentProjectPath, sessionId: agentSessionID, turnIndex: index, note,
      });
      turn.summary_note = note;
      const article = getElement("agent-transcript").querySelector(`article[data-turn-index="${index}"]`);
      if (article) {
        article.dataset.summaryNote = note ?? "";
        article.querySelector(".agent-summary-note").value = note ?? "";
      }
      return true;
    } catch (error) {
      reportError(displayError(error));
      return false;
    } finally {
      agentBusy = false;
      updateAgentControls();
    }
  }

  getElement("agent-transcript").addEventListener("change", async (event) => {
    const select = event.target.closest(".agent-summary-note");
    if (!select) return;
    const index = Number(select.dataset.turnIndex);
    if (!await saveSummaryNote(index, select.value || null, (error) => { agentStatus.textContent = error; })) {
      select.value = agentTurns[index]?.summary_note ?? "";
    }
  });

  // 会話内の選択位置を優先し、どの往復にも選択がなければ最新の保存済み往復を使う
  getElement("agent-summary-notes").addEventListener("click", () => {
    if (!agentTurns.length || summaryDialog.open) return;
    const anchor = window.getSelection()?.anchorNode;
    const element = anchor instanceof Element ? anchor : anchor?.parentElement;
    const article = element?.closest("#agent-transcript article[data-turn-index]");
    summaryTurn.replaceChildren(...agentTurns.map((turn, index) => {
      const prompt = turn.prompt.replace(/\s+/g, " ").trim();
      const excerpt = prompt.length > 72 ? prompt.slice(0, 72) + "…" : prompt;
      return new Option(t("第{number}往復", { number: index + 1 }) + " · " + excerpt, String(index));
    }));
    summaryTurn.value = article?.dataset.turnIndex ?? String(agentTurns.length - 1);
    summaryValue.value = agentTurns[Number(summaryTurn.value)]?.summary_note ?? "";
    summaryStatus.textContent = "";
    summaryDialog.showModal();
  });
  summaryTurn.addEventListener("change", () => {
    summaryValue.value = agentTurns[Number(summaryTurn.value)]?.summary_note ?? "";
    summaryStatus.textContent = "";
  });
  getElement("agent-summary-close").addEventListener("click", () => summaryDialog.close());
  getElement("agent-summary-notes-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    if (!summaryTurn.value) return;
    summaryStatus.textContent = "";
    const saved = await saveSummaryNote(Number(summaryTurn.value), summaryValue.value || null,
      (error) => { summaryStatus.textContent = error; });
    if (saved) summaryDialog.close();
  });

  // 既存の自動生成版に加え、同じ往復に保存した手動生成版を識別する
  function contextVersion(key) {
    if (!key) return null;
    const [turn, manual] = key.split(":").map(Number);
    return manual === undefined
      ? agentTurns[turn]?.context_summary
      : agentTurns[turn]?.manual_summaries?.[manual];
  }

  function activeContextKey() {
    for (let index = agentTurns.length - 1; index >= 0; index--) {
      const turn = agentTurns[index];
      const restored = turn.context_restored_from;
      if (Number.isInteger(restored) && restored <= index) {
        const key = Number.isInteger(turn.context_restored_manual)
          ? `${restored}:${turn.context_restored_manual}` : String(restored);
        if (contextVersion(key)) return key;
      }
      if (turn.manual_summaries?.length) return `${index}:${turn.manual_summaries.length - 1}`;
      if (turn.context_summary) return String(index);
    }
    return "";
  }

  function refreshContextVersions(preferred) {
    const select = getElement("agent-context-version");
    const active = activeContextKey();
    const versions = agentTurns.flatMap((turn, index) => [
      ...(turn.context_summary ? [String(index)] : []),
      ...(turn.manual_summaries ?? []).map((_, manual) => `${index}:${manual}`),
    ]);
    select.replaceChildren(...versions.map((source, ordinal) =>
      new Option(`v${ordinal + 1}${source === active ? t("（現在）") : ""}`, source)).reverse());
    select.value = versions.includes(preferred) ? preferred : active;
    renderContextVersion();
  }

  /// 送信の種類とサーバーから取得できた計測値を同じ表示にまとめる
  function modelRequestLabel(record) {
    const labels = { normal: "通常生成", intent: "依頼判定", explanation: "補足説明", compaction: "圧縮", rebuild: "再要約" };
    return t("{kind} · {tokens} tokens", {
      kind: labels[record.kind] ? t(labels[record.kind]) : String(record.kind ?? "unknown"), tokens: (record.input_tokens ?? 0).toLocaleString(uiLocale()),
    });
  }

  /// 選んだ送信の本文だけをバックエンドから取得し、対話を切り替えた場合は結果を破棄する
  async function showModelRequest(loadBody = true) {
    const view = ++modelRequestView;
    const requestId = Number(getElement("agent-context-request").value);
    const record = modelRequests.find((item) => item.id === requestId);
    const body = getElement("agent-context-request-body");
    const stats = getElement("agent-context-request-stats");
    if (loadBody) {
      body.textContent = "";
      delete body.dataset.requestId;
    }
    if (!record) {
      stats.textContent = t("起動中の送信記録はまだありません。");
      return;
    }
    const timing = record.timings ?? {};
    stats.textContent = t("再利用 {cached} · 新規計算 {evaluated} · 入力処理 {ms} ms", {
      cached: timing.cache_n ?? "—", evaluated: timing.prompt_n ?? "—", ms: timing.prompt_ms ?? "—",
    });
    if (!loadBody) return;
    try {
      const payload = await invoke("agent_model_requests", { projectPath: agentProjectPath, sessionId: agentSessionID, requestId });
      if (view === modelRequestView) {
        body.textContent = JSON.stringify(payload, null, 2);
        body.dataset.requestId = String(requestId);
      }
    } catch (error) {
      if (view === modelRequestView) stats.textContent = displayError(error);
    }
  }

  async function refreshModelRequests(loadBody = true) {
    const view = ++modelRequestView;
    try {
      const list = await invoke("agent_model_requests", { projectPath: agentProjectPath, sessionId: agentSessionID });
      if (view !== modelRequestView) return;
      modelRequests = list;
      if (!agentBusy) {
        showInputBudget(list.find((record) => record.kind === "normal")?.input_tokens, agentTurns.at(-1)?.input_limit);
      }
      if (!getElement("agent-context-dialog").open) return;
      const select = getElement("agent-context-request");
      const previous = select.value;
      select.replaceChildren(...list.map((record) => new Option(modelRequestLabel(record), record.id)));
      if (list.some((record) => String(record.id) === previous)) select.value = previous;
      await showModelRequest(loadBody || getElement("agent-context-request-body").dataset.requestId !== select.value);
    } catch (error) {
      if (view === modelRequestView) getElement("agent-context-request-stats").textContent = displayError(error);
    }
  }

  getElement("agent-context-request").addEventListener("change", () => void showModelRequest());

  function renderContextVersion() {
    const dialog = getElement("agent-context-dialog");
    if (!dialog.open) return;
    const select = getElement("agent-context-version");
    const summary = contextVersion(select.value);
    const active = activeContextKey();
    const rawTurns = agentTurns.slice(summary?.through ?? 0).filter((turn) => !turn.error);
    const raw = rawTurns.length;
    getElement("agent-context-raw").textContent = rawTurns.map((turn) =>
      [t("依頼") + "\n" + turn.prompt, turn.selection?.content, t("回答") + "\n" + displayedReply(turn)].filter(Boolean).join("\n\n")).join("\n\n────────\n\n");
    const boundary = getElement("agent-context-boundary");
    boundary.disabled = agentBusy || agentApplying || agentRestoringContext || !boundary.options.length;
    getElement("agent-context-rebuild").disabled = boundary.disabled;
    getElement("agent-context-cancel").hidden = !agentContextRequestId;
    getElement("agent-context-description").textContent = summary
      ? t("第{through}往復までの完了往復を要約。以降の完了往復は原文で{raw}件。作成時の入力: {before} → {after} tokens", { through: summary.through, raw, before: summary.before_tokens.toLocaleString(uiLocale()), after: summary.after_tokens.toLocaleString(uiLocale()) })
      : t("要約はまだありません。完了往復{raw}件を原文で保持しています。", { raw });
    getElement("agent-context-summary").textContent = summary?.text ?? "";
    select.disabled = agentRestoringContext || !select.options.length;
    getElement("agent-context-close").disabled = agentRestoringContext;
    const through = Number(boundary.value);
    const eligible = through > (contextVersion(active)?.through ?? 0) && agentTurns.slice(through).some(turn => !turn.error);
    getElement("agent-context-compact").disabled = !eligible || agentBusy || agentApplying || agentRestoringContext;
    getElement("agent-context-restore").disabled = !summary || select.value === active || agentBusy || agentApplying || agentRestoringContext;
  }

  getElement("agent-context").addEventListener("click", () => {
    void refreshModelRequests();
    getElement("agent-context-status").textContent = "";
    getElement("agent-context-dialog").showModal();
    const boundary = getElement("agent-context-boundary");
    const completed = agentTurns.flatMap((turn, index) => turn.error ? [] : [index + 1]);
    // 最新の完了往復は圧縮・再要約のどちらでも原文で残す
    completed.pop();
    boundary.replaceChildren(...completed.map((end) => new Option(t("第{turn}往復まで", { turn: end }), String(end))));
    boundary.value = String(completed.at(-1) ?? "");
    if (boundary.selectedIndex === -1 && boundary.options.length) boundary.selectedIndex = 0;
    refreshContextVersions();
  });
  getElement("agent-context-boundary").addEventListener("change", renderContextVersion);
  getElement("agent-context-version").addEventListener("change", () => {
    getElement("agent-context-status").textContent = "";
    renderContextVersion();
  });
  getElement("agent-context-dialog").addEventListener("cancel", (event) => {
    if (agentRestoringContext) event.preventDefault();
  });
  getElement("agent-context-restore").addEventListener("click", async () => {
    const select = getElement("agent-context-version");
    if (agentBusy || agentApplying || agentRestoringContext || select.value === "") return;
    const sourceKey = select.value;
    const [sourceIndex, manualIndex = null] = sourceKey.split(":").map(Number);
    agentRestoringContext = true;
    renderContextVersion();
    const status = getElement("agent-context-status");
    try {
      const turns = await invoke("agent_restore_context", {
        projectPath: agentProjectPath, sessionId: agentSessionID, sourceIndex, manualIndex,
      });
      // 対話本文は同じなので、スクロールやThinkingの表示を保つ
      agentTurns = turns;
      refreshContextVersions(sourceKey);
      setLocalizedStatus(status, "次の送信には、選んだ要約とその境界より後ろの原文を使います。");
    } catch (error) {
      status.textContent = displayError(error);
    } finally {
      agentRestoringContext = false;
      renderContextVersion();
    }
  });

  let agentContextRequestId = null;

  async function generateAgentContext(rebuildThrough = null) {
    if (agentBusy || agentApplying || agentRestoringContext) return;
    const compactThrough = rebuildThrough ? null : Number(getElement("agent-context-boundary").value);
    const confirmation = rebuildThrough
      ? t("第{turn}往復までの原文から再要約しますか？", { turn: rebuildThrough })
      : t("第{turn}往復までを圧縮し、以降を原文で残しますか？", { turn: compactThrough });
    if (!await confirmAction(confirmation)) return;
    agentContextRequestId = `mokuji-context-${Date.now()}-${++agentRequestSequence}`;
    getElement("agent-context-cancel").disabled = false;
    agentBusy = true;
    agentRestoringContext = true;
    updateAgentControls();
    const status = getElement("agent-context-status");
    setLocalizedStatus(status, "圧縮前の入力を計数しています…");
    const progress = new tauri.core.Channel();
    progress.onmessage = ({ kind }) => {
      if (kind === "model_request") {
        void refreshModelRequests(false);
        return;
      }
      setLocalizedStatus(status, kind === "summarizing" ? "要約を生成しています…" : "圧縮前の入力を計数しています…");
    };
    try {
      agentTurns = await invoke("agent_compact_now", {
        projectPath: agentProjectPath, sessionId: agentSessionID, progress, rebuildThrough, compactThrough, requestId: agentContextRequestId,
        promptLanguage: uiLocale(), replyLanguage: preferences.replyLanguage,
      });
      refreshContextVersions();
      setLocalizedStatus(status, rebuildThrough ? "原文から作った新しい要約を保存しました。" : "圧縮した要約を保存しました。");
    } catch (error) {
      status.textContent = displayError(error);
    } finally {
      progress.onmessage = () => {};
      agentContextRequestId = null;
      agentRestoringContext = false;
      agentBusy = false;
      updateAgentControls();
    }
  }

  getElement("agent-context-compact").addEventListener("click", () => void generateAgentContext());
  getElement("agent-context-rebuild").addEventListener("click", () => {
    const end = Number(getElement("agent-context-boundary").value);
    if (end > 0) void generateAgentContext(end);
  });
  getElement("agent-context-cancel").addEventListener("click", async (event) => {
    const button = event.currentTarget;
    const requestId = agentContextRequestId;
    if (!requestId) return;
    button.disabled = true;
    try {
      const stopped = await invoke("agent_cancel", { requestId });
      if (!stopped && agentContextRequestId === requestId) button.disabled = false;
    } catch (error) {
      if (agentContextRequestId === requestId) {
        getElement("agent-context-status").textContent = displayError(error);
        button.disabled = false;
      }
    }
  });

  // 実行上限をプロジェクト単位で取得し、利用者が保存した値を次回の送信に適用する
  const agentLimitsDialog = getElement("agent-limits-dialog");
  const agentLimitsForm = getElement("agent-limits-form");
  const agentLimitsStatus = getElement("agent-limits-status");
  getElement("agent-run-limits").addEventListener("click", async () => {
    if (!agentProjectPath || agentBusy || agentApplying) return;
    agentBusy = true;
    updateAgentControls();
    try {
      const limits = await invoke("agent_run_limits", { projectPath: agentProjectPath });
      for (const [key, value] of Object.entries(limits)) agentLimitsForm.elements.namedItem(key).value = value;
      agentLimitsStatus.textContent = "";
      agentLimitsDialog.showModal();
    } catch (error) {
      agentStatus.textContent = displayError(error);
    } finally {
      agentBusy = false;
      updateAgentControls();
    }
  });
  getElement("agent-limits-close").addEventListener("click", () => agentLimitsDialog.close());
  agentLimitsDialog.addEventListener("cancel", (event) => {
    if (agentBusy) event.preventDefault();
  });
  agentLimitsForm.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (agentBusy || agentApplying) return;
    const limits = Object.fromEntries(Array.from(new FormData(agentLimitsForm), ([key, value]) => [key, Number(value)]));
    agentBusy = true;
    updateAgentControls();
    for (const element of agentLimitsForm.elements) element.disabled = true;
    try {
      await invoke("agent_save_run_limits", { projectPath: agentProjectPath, limits });
      agentLimitsDialog.close();
    } catch (error) {
      agentLimitsStatus.textContent = displayError(error);
    } finally {
      for (const element of agentLimitsForm.elements) element.disabled = false;
      agentBusy = false;
      updateAgentControls();
    }
  });

  // 確認画面で用途と実行内容を表示し、利用者が選んだ登録手順だけを実行する
  const verifyDialog = getElement("agent-verify-dialog");
  const verifyPurpose = getElement("agent-verify-purpose");
  const verifyStatus = getElement("agent-verify-status");
  const verifyOutput = getElement("agent-verify-output");
  const verifyLabels = { build: "ビルド", run: "実行", test: "テスト" };
  let verifySteps = {};
  let verifyRequest = null;
  let verifyReport = "";

  // Python実行要求の確認と、現在の依頼に限定した自動承認を管理する
  const commandDialog = getElement("agent-command-dialog");
  const pythonDialog = getElement("agent-python-dialog");
  const gitDialog = getElement("agent-git-dialog");
  let toolApprovalID = null;

  const autoPython = getElement("agent-auto-python");
  const approveNextPython = getElement("agent-python-approve-next");
  async function setAutoPython(enabled) {
    if (!agentRequestID) return false;
    return await invoke("agent_python_auto_approve", { requestId: agentRequestID, enabled });
  }
  autoPython.addEventListener("change", async () => {
    if (!agentRequestID) return;
    const enabled = autoPython.checked;
    try {
      if (!await setAutoPython(enabled)) autoPython.checked = false;
    } catch (error) {
      autoPython.checked = false;
      setLocalizedStatus(agentStatus, "Python自動承認を変更できませんでした: {error}", { error: displayError(error) });
    }
  });
  async function respondToToolApproval(approved) {
    if (!toolApprovalID || !agentRequestID) return;
    if (approved && pythonDialog.open && approveNextPython.checked) {
      try {
        if (await setAutoPython(true)) autoPython.checked = true;
      } catch (error) {
        setLocalizedStatus(agentStatus, "Python自動承認を変更できませんでした: {error}", { error: displayError(error) });
      }
    }
    const approvalId = toolApprovalID;
    const requestId = agentRequestID;
    toolApprovalID = null;
    if (commandDialog.open) commandDialog.close();
    if (pythonDialog.open) pythonDialog.close();
    if (gitDialog.open) gitDialog.close();
    try {
      await invoke("agent_approve_tool", { requestId, approvalId, approved });
    } catch (error) {
      setLocalizedStatus(agentStatus, "実行の確認を返せませんでした: {error}", { error: displayError(error) });
    }
  }

  getElement("agent-command-approve").addEventListener("click", () => { void respondToToolApproval(true); });
  getElement("agent-command-deny").addEventListener("click", () => { void respondToToolApproval(false); });
  commandDialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    void respondToToolApproval(false);
  });
  getElement("agent-python-approve").addEventListener("click", () => { void respondToToolApproval(true); });
  getElement("agent-python-deny").addEventListener("click", () => { void respondToToolApproval(false); });
  pythonDialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    void respondToToolApproval(false);
  });

  getElement("agent-git-approve").addEventListener("click", () => { void respondToToolApproval(true); });
  getElement("agent-git-deny").addEventListener("click", () => { void respondToToolApproval(false); });
  gitDialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    void respondToToolApproval(false);
  });

  // メニュー選択は利用者の既定値として保存し、AIツールのリポジトリ指定とは共有しない
  let nativeGitRefresh = 0;
  async function refreshNativeGitMenu(project = agentProjectPath || preferences.lastAgentProject) {
    const version = ++nativeGitRefresh;
    const git = project ? await invoke("agent_git_menu_roots", { projectPath: project })
      : { root_exists: false, repositories: [] };
    if (version !== nativeGitRefresh) return null;
    const entries = project ? [["project", "."], ...git.repositories.map((entry) => [entry.alias, entry.path])] : [];
    const saved = preferences.agentGitSelections?.[project];
    const selected = entries.some(([alias]) => alias === saved) ? saved
      : !git.root_exists && git.repositories.length === 1 ? git.repositories[0].alias : "project";
    await invoke("set_git_menu_selection", { entries, selected });
    return { ...git, entries, selected };
  }

  async function rememberGitRepository(project, alias) {
    preferences.agentGitSelections ??= {};
    preferences.agentGitSelections[project] = alias;
    await savePreferences();
  }

  // 入力や結果を、対象リポジトリの見出しと一緒に表示する
  function gitMenuPrompt(heading, details, { first = "", second = "", third = "", input = false, branch = null, resolution = null } = {}) {
    const dialog = getElement("agent-git-menu-dialog");
    const message = getElement("agent-git-menu-message");
    const primary = getElement("agent-git-menu-first");
    const alternate = getElement("agent-git-menu-second");
    const manual = getElement("agent-git-menu-third");
    getElement("agent-git-menu-heading").textContent = heading;
    getElement("agent-git-menu-output").textContent = details;
    getElement("agent-git-menu-message-label").hidden = !input && !resolution;
    getElement("agent-git-menu-message-caption").textContent = t(resolution ? "解決後の本文" : "コミットメッセージ");
    dialog.classList.toggle("git-resolution-dialog", Boolean(resolution));
    message.value = resolution?.draft ?? "";
    const branchName = getElement("agent-git-menu-branch-name");
    const branchSelect = getElement("agent-git-menu-branch-select");
    getElement("agent-git-menu-branch-label").hidden = !branch;
    getElement("agent-git-menu-branch-caption").textContent = branch?.label ?? "";
    branchName.value = "";
    branchName.hidden = Array.isArray(branch?.choices);
    branchSelect.hidden = !branchName.hidden;
    branchSelect.replaceChildren(...(branch?.choices ?? []).map((name) => new Option(name, name)));
    primary.textContent = first;
    primary.hidden = !first;
    alternate.textContent = second;
    alternate.hidden = !second;
    manual.textContent = third;
    manual.hidden = !third;
    dialog.returnValue = "cancel";
    return new Promise((resolve) => {
      const lifetime = new AbortController();
      const finish = (choice) => {
        lifetime.abort();
        if (dialog.open) dialog.close(choice);
        resolve({ choice, message: message.value, branch: branchName.hidden ? branchSelect.value : branchName.value.trim() });
      };
      dialog.addEventListener("submit", (event) => {
        event.preventDefault();
        finish(event.submitter?.value ?? "cancel");
      }, { signal: lifetime.signal });
      dialog.addEventListener("cancel", (event) => {
        event.preventDefault();
        finish("cancel");
      }, { signal: lifetime.signal });
      dialog.showModal();
      if (input) message.focus();
      else if (branch) (branchName.hidden ? branchSelect : branchName).focus();
    });
  }

  // 既存の承認ダイアログと同じ要求IDを使い、Rust側へ利用者の選択を返す
  async function runManualGit(projectPath, repository, action, args = {}, createPath = null) {
    const progress = new tauri.core.Channel();
    const requestId = crypto.randomUUID();
    agentRequestID = requestId;
    progress.onmessage = ({ kind, text }) => {
      if (kind === "git_approval") showGitApproval(text);
      else if (kind === "git_worktree_check") replyToGitWorktreeCheck(requestId, text.check_id);
    };
    try {
      return await invoke("agent_git_menu_run", {
        projectPath, repository, action, arguments: args, createPath, requestId, progress,
      });
    } finally {
      toolApprovalID = null;
      agentRequestID = null;
      if (gitDialog.open) gitDialog.close();
      progress.onmessage = () => {};
    }
  }

  // 手動操作でもAI対話でも、承認の前後にエディターの現在の未保存パスをRustへ返す
  function replyToGitWorktreeCheck(requestId, checkId) {
    void invoke("agent_auto_apply_ready", {
      requestId, proposalId: checkId, dirtyPaths: agentStopping ? null : documents.dirtyPaths(),
    }).catch(console.error);
  }

  function showGitApproval(text) {
    renderGitTarget(text.repository);
    getElement("agent-git-approval-target").textContent = `Git · ${text.repository}`;
    toolApprovalID = text.approval_id;
    getElement("agent-git-preview").textContent = text.preview;
    setLocalizedStatus(agentStatus, "Git操作の確認を待っています…");
    if (!gitDialog.open) gitDialog.showModal();
  }

  function gitStatusText(text) {
    const lines = (text ?? "").trimEnd().split("\n");
    const paths = lines.filter((line) => !line.startsWith("##") && line.length > 3);
    const groups = [
      ["未追跡", paths.filter((line) => line.startsWith("??"))],
      ["未ステージ", paths.filter((line) => !line.startsWith("??") && line[1] !== " ")],
      ["ステージ済み", paths.filter((line) => !line.startsWith("??") && line[0] !== " ")],
    ];
    return [lines.find((line) => line.startsWith("##")), ...groups.map(([label, entries]) =>
      t(label) + "\n" + (entries.join("\n") || "—"))].filter(Boolean).join("\n\n");
  }

  const gitBranchMenuActions = {
    "git-menu-create-branch": ["git_create_branch", "新しいブランチ名"],
    "git-menu-switch-branch": ["git_switch_branch", "切り替え先のブランチ"],
    "git-menu-merge-branch": ["git_merge", "取り込むブランチ"],
  };

  /// 現在のブランチを確認し、新規名の入力またはローカルブランチの選択から承認へ進む
  async function runGitMenuBranch(project, repository, [action, label]) {
    const listing = await runManualGit(project, repository, "git_branches");
    const current = listing.current_branch;
    let choices;
    if (action !== "git_create_branch") {
      choices = listing.output.split("\n").map((line) => line.slice(2).split(" ")[0])
        .filter((branch) => branch && branch !== current);
      if (!choices.length) throw new Error(t("選択できる別のローカルブランチがありません"));
    }
    const prompt = await gitMenuPrompt(`Git · ${repository}`,
      `${listing.path}\n${t("現在のブランチ")} ${current ?? "—"}`,
      { first: t("操作を確認…"), branch: { label: t(label), choices } });
    if (prompt.choice !== "first" || !prompt.branch) return;
    const result = await runManualGit(project, repository, action, { branch: prompt.branch });
    if (result.status !== "merge_conflict") return result;
    return resolveGitMenuMerge(project, repository, prompt.branch, result);
  }

  /// 競合の一覧を提示し、各ファイルの採用内容が揃った場合だけRustへ最終承認を依頼する
  async function resolveGitMenuMerge(project, repository, branch, conflict) {
    const heading = `Git · ${repository}`;
    const start = await gitMenuPrompt(heading, [conflict.path, conflict.message].join("\n\n"),
      { first: t("競合を解決…") });
    if (start.choice !== "first") return;
    const choices = Object.create(null);
    for (const [index, file] of conflict.files.entries()) {
      const description = t("差分の − は現在側、＋ は取り込み側です。手修正では下の本文を編集します。");
      let draft = file.draft;
      for (;;) {
        const pick = await gitMenuPrompt(`${heading} · ${index + 1}/${conflict.files.length}`,
          [file.path, description, file.diff].join("\n\n"), {
            resolution: { draft },
            first: t("現在側を採用"), second: t("取り込み側を採用"), third: t("修正した本文を採用"),
          });
        if (pick.choice === "cancel") return;
        if (pick.choice === "first" || pick.choice === "second") {
          choices[file.path] = { kind: pick.choice === "first" ? "current" : "incoming" };
          break;
        }
        draft = pick.message;
        const markers = draft.split("\n").some(line =>
          (/^<+ /.test(line) && line.trimEnd().endsWith(` ${conflict.head}`))
          || (/^>+ /.test(line) && line.trimEnd().endsWith(` ${conflict.tip}`)));
        if (!markers && draft !== file.draft && new TextEncoder().encode(draft).byteLength <= 128 * 1024
            && !draft.includes("\0")) {
          const originalUsesCRLF = file.draft.includes("\r\n") && !file.draft.replaceAll("\r\n", "").includes("\n");
          choices[file.path] = { kind: "manual", content: originalUsesCRLF ? draft.replace(/\r?\n/g, "\r\n") : draft };
          break;
        }
        await gitMenuPrompt(heading, t("競合マーカーを取り除き、128 KiB以内で解決後の本文を入力してください。"));
      }
    }
    return runManualGit(project, repository, "git_resolve_merge", {
      branch, resolution: { root: conflict.path, head: conflict.head, tip: conflict.tip, tree: conflict.tree, choices },
    });
  }

  /// プロジェクトを切り替えず、ネイティブメニューから選んだ操作を実行する
  async function handleGitMenu(id) {
    const project = agentProjectPath || preferences.lastAgentProject;
    if (!project) {
      setLocalizedStatus(agentStatus, "プロジェクトを選択してください");
      setAgentPage(true);
      return;
    }
    if (agentBusy || agentApplying || document.querySelector("dialog[open]")) return;
    agentBusy = true;
    updateAgentControls();
    try {
      const git = await refreshNativeGitMenu(project);
      if (!git) return;
      if (id.startsWith("git-repo:")) {
        const name = id.slice("git-repo:".length);
        if (!git.entries.some(([alias]) => alias === name)) return;
        await rememberGitRepository(project, name);
        renderGitTarget(name);
        await refreshNativeGitMenu(project);
        return;
      }
      if (id === "git-menu-init" || id === "git-menu-add") {
        const creating = id === "git-menu-init";
        const location = creating ? await gitMenuPrompt(t("リポジトリの作成…"), projectFolder(project),
          { first: t("作業フォルダー直下"), second: t("配下のフォルダーを選択…") }) : { choice: "second" };
        if (location.choice === "cancel" || !location.choice) return;
        let entry = null;
        if (location.choice === "second") {
          const chosen = await open({ directory: true, defaultPath: projectFolder(project),
            title: t("Gitリポジトリのフォルダーを選択") });
          if (typeof chosen !== "string") return;
          const path = await invoke("agent_git_repository_relative", { projectPath: projectFolder(project), path: chosen, existing: !creating });
          const prior = git.repositories.find((item) => item.path === path);
          let alias = prior?.alias;
          if (!alias) {
            const base = basename(path).toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 58) || "repo";
            alias = base;
            for (let n = 2; alias === "project" || git.repositories.some((item) => item.alias === alias); n++) alias = base + "-" + n;
          }
          entry = { alias, path, prior };
        }
        const alias = entry?.alias ?? "project";
        if (creating) {
          const result = await runManualGit(project, alias, "git_init", {}, entry?.path ?? null);
          if (!["initialized", "already_initialized"].includes(result.status)) return;
        }
        if (entry && !entry.prior) {
          await invoke("agent_save_git_repositories", { projectPath: project,
            repositories: [...git.repositories, { alias, path: entry.path }] });
        }
        await rememberGitRepository(project, alias);
        renderGitTarget(alias);
        await refreshNativeGitMenu(project);
        return;
      }
      const alias = git.selected;
      const branchAction = gitBranchMenuActions[id];
      const scope = branchAction ? null : await invoke("agent_git_menu_scope", { projectPath: project, repository: alias });
      const heading = `Git · ${alias}`;
      if (id === "git-menu-ignore") {
        if (scope.ignore_exists === null) throw new Error(t(".gitignoreにはリポジトリ内の通常ファイルを使用してください"));
        setAgentPage(false);
        await documents.openGitIgnore(scope.ignore_path, scope.ignore_exists);
        return;
      }
      let result;
      if (branchAction) {
        result = await runGitMenuBranch(project, alias, branchAction);
      } else if (id === "git-menu-status") {
        result = await runManualGit(project, alias, "git_status");
      } else if (id === "git-menu-stage") {
        const selected = await open({ multiple: true, defaultPath: scope.path,
          title: t("ステージする保存済みファイルを選択") });
        const paths = typeof selected === "string" ? [selected] : selected;
        if (!paths?.length) return;
        for (const saved of documents.dirtyPaths()) {
          for (const path of paths) {
            if (await invoke("same_file_path", { sourcePath: saved, destinationPath: path })) {
              throw new Error(t("選んだ文書を保存してからステージしてください"));
            }
          }
        }
        const relative = await invoke("agent_git_menu_paths", { projectPath: project, repository: alias, paths });
        result = await runManualGit(project, alias, "git_stage", { paths: relative });
      } else if (id === "git-menu-commit") {
        const input = await gitMenuPrompt(heading, scope.path, { input: true, first: t("差分を確認…") });
        if (input.choice !== "first" || !input.message.trim()) return;
        result = await runManualGit(project, alias, "git_commit", { message: input.message });
      }
      if (!result || result.status === "approval_declined") return;
      renderGitTarget(alias);
      const summary = id === "git-menu-status"
        ? result.status === "ok" ? gitStatusText(result.output) : t("Gitリポジトリは未作成です")
        : [
          t({
            committed: "コミットしました",
            staged: "ステージしました",
            branch_created: "ブランチを作成しました",
            branch_switched: "ブランチを切り替えました",
            merged: "マージしました",
            already_on_branch: "すでにこのブランチを開いています",
            already_up_to_date: "取り込むコミットはありません",
          }[result.status] ?? result.status),
          result.source_branch ? `${result.source_branch} → ${result.branch}` : result.branch,
          result.commit,
        ].filter(Boolean).join("\n");
      if (result.worktree_changed) await documents.refreshDirectory();
      await gitMenuPrompt(heading, [result.path ?? scope?.path, summary, result.note].filter(Boolean).join("\n\n"));
    } catch (error) {
      await gitMenuPrompt("Git", displayError(error));
    } finally {
      agentBusy = false;
      if (!agentStopping) setLocalizedStatus(agentStatus, "送信できます");
      agentStopping = false;
      updateAgentControls();
    }
  }

  void tauri.event.listen("agent-git-menu", ({ payload }) => void handleGitMenu(payload)).catch(console.error);

  const reviewDialog = getElement("workflow-review");
  const reviewClose = getElement("review-close");
  let reviewMaterial, reviewID;
  void tauri.event.listen("agent-review", () => {
    if (agentBusy || agentApplying || document.querySelector("dialog[open]")) return;
    const source = documents.reviewSource();
    if (!source?.source.trim() || !agentPage.classList.contains("hidden")) {
      setMessage(t("編集ページでレビュー対象を開いてください"));
      return;
    }
    const { selected, ...material } = source;
    reviewMaterial = material;
    getElement("review-target").textContent = material.filename + " · " + t(selected ? "選択範囲" : "文書全体") + " · L" + material.firstLine;
    getElement("review-status").textContent = "";
    getElement("review-criteria").value = "";
    reviewDialog.showModal();
  }).catch(console.error);
  reviewClose.onclick = async () => {
    if (!reviewID) return reviewDialog.close();
    await invoke("agent_cancel", {requestId:reviewID}).catch(console.error);
  };
  reviewDialog.oncancel = event => { if (reviewID) { event.preventDefault(); reviewClose.click(); } };
  reviewDialog.querySelector("form").onsubmit = async event => {
    event.preventDefault();
    if (agentBusy || agentApplying) return;
    agentBusy = true;
    reviewID = "review-" + Date.now();
    const status = getElement("review-status");
    const controls = [...reviewDialog.querySelectorAll("#review-start,select,textarea")];
    controls.forEach(el => el.disabled = true);
    reviewClose.textContent = t("中断");
    status.textContent = t("レビュー中…");
    updateAgentControls();
    try {
      const reply = await invoke("agent_review", {requestId:reviewID, language:uiLocale(),
        material:{...reviewMaterial, kind:getElement("review-kind").value, criteria:getElement("review-criteria").value}});
      reviewDialog.close();
      setAgentPage(false);
      documents.openReply(reply.text + (reply.length ? "\n\n" + t("生成上限に達しました。続きを依頼できます") : ""), "independent-review.md");
    } catch (error) { status.textContent = t(displayError(error)); }
    finally {
      reviewID = null;
      agentBusy = false;
      controls.forEach(el => el.disabled = false);
      reviewClose.textContent = t("キャンセル");
      updateAgentControls();
    }
  };

  const hookDialog = getElement("workflow-hooks");
  getElement("agent-hooks").onclick = async () => {
    const projectPath = agentProjectPath;
    try {
      const settings = await invoke("agent_hooks", { projectPath });
      if (agentBusy || projectPath !== agentProjectPath) return;
      const fields = [...hookDialog.querySelectorAll("input")];
      for (const field of fields) field.checked = settings[field.name];
      hookDialog.returnValue = "";
      hookDialog.showModal();
      await new Promise(resolve => hookDialog.addEventListener("close",resolve,{once:true}));
      if (hookDialog.returnValue === "save") await invoke("agent_hooks", {projectPath,
        settings:Object.fromEntries(fields.map(field=>[field.name,field.checked]))});
    } catch(error) {agentStatus.textContent=displayError(error);}
  };

  function hookText(report) {
    const {subject:path, first, second} = report;
    switch(report.kind){
      case "saveCheck": return t("保存後の点検 {path} · 行末空白 {first}行 · 末尾改行 {end}",{path,first,end:t(second?"なし":"問題なし")});
      case "saveCheckUnavailable": return t("保存後の点検 {path} · 本文を取得できません",{path});
      case "turnSummary": return t("依頼終了 · 成功 {first}件 / 失敗 {second}件",{first,second});
      case "buildFailure": return t("ビルド失敗") + " · " + (path || t("実行結果を参照してください"));
      default:return "";
    }
  }

  const saveDialog = getElement("workflow-save");
  function unchanged(doc) {
    return documents.pendingDocuments().some(now => doc.tab === now.tab && doc.expected === now.expected && doc.path === now.path && doc.content === now.content);
  }
  async function approveSave(requestId, event) {
    let approved = false;
    try {
      const doc = documents.pendingDocuments().find(d => d.path === event.path && d.content === event.content);
      if (!doc || requestId !== agentRequestID || agentStopping) return;
      getElement("workflow-path").textContent = doc.path;
      getElement("workflow-content").textContent = doc.content;
      saveDialog.returnValue = "";
      saveDialog.showModal();
      await new Promise(resolve => saveDialog.addEventListener("close",resolve,{once:true}));
      if (saveDialog.returnValue !== "save" || requestId !== agentRequestID || agentStopping || !unchanged(doc)) return;
      approved = true;
    } finally {
      await invoke("agent_approve_tool",{requestId,approvalId:event.approval_id,approved}).catch(console.error);
    }
  }

  // 再検証は一つの対話に結果を残し、モデルには利用者が添付を選んだときだけ渡す
  let recheckDocuments = [];
  function describeRun(run) {
    const lines = [new Date(run.date).toLocaleString(),t(({passed:"成功",failed:"失敗",cancelled:"中断"})[run.state] || run.state),
      run.error, run.storage_error, ...run.saved.map(s=>s.path), ...run.reports.map(hookText)];
    for (const step of run.steps) {
      lines.push(t(verifyLabels[step.purpose])+" · "+step.status,JSON.stringify(step.command),step.error,step.stdout,step.stderr);
      if (step.changes) {
        lines.push(t("解消 {resolved}件 / 新規 {added}件",{resolved:step.changes.resolved.length,added:step.changes.new.length}));
        for (const [key,label] of [["resolved","解消"],["new","新規"]]) {
          for (const d of step.changes[key]) lines.push(t(label)+" "+d.location+" "+d.message);
        }
      }
    }
    return lines.filter(Boolean).join("\n");
  }
  // 再検証の状態と末尾を一緒に渡し、末尾の途中から始まる絵文字を除く
  function recheckReport(run) {
    const status = t(({passed:"成功",failed:"失敗",cancelled:"中断"})[run.state] || run.state);
    return t("再検証…") + " · " + status + "\n" + describeRun(run).slice(-2400).replace(/^[\uDC00-\uDFFF]/, "");
  }
  function addVerification(run) {
    const item = document.createElement("details");
    const heading = document.createElement("summary");
    heading.textContent = new Date(run.date).toLocaleString()+" · "+run.state;
    const output = document.createElement("pre");
    output.textContent = describeRun(run);
    const attach = document.createElement("button");
    attach.type = "button";
    attach.textContent = t("結果を依頼に添える");
    attach.onclick = () => {
      if (verifyRequest || agentBusy || agentApplying) return;
      verifyReport = recheckReport(run);
      getElement("agent-verify-attach").disabled = false;
      getElement("agent-verify-attach").click();
    };
    item.append(heading,output,attach);
    getElement("recheck-items").prepend(item);
  }
  function chooseDocuments() {
    const options = getElement("recheck-options");
    options.replaceChildren();
    recheckDocuments = [];
    const prefix = projectFolder(agentProjectPath).replace(/[\\/]$/, "")+(agentProjectPath.includes("\\")?"\\":"/");
    // 履歴を新しい候補からたどり、直近の適用対象で現在も編集中のものだけを勧める
    const last = agentProposals.find(item => item.applied);
    const suggested = new Set(last?.files?.length ? last.files.map(file => file.path) : [last?.path]);
    for (const doc of documents.pendingDocuments().filter(d=>d.path.startsWith(prefix))) {
      const box = document.createElement("input");
      box.type = "checkbox";
      const label = document.createElement("label");
      const relative = doc.path.slice(prefix.length);
      box.checked = suggested.has(relative.split(prefix.slice(-1)).join("/"));
      label.append(box,relative);
      const detail = document.createElement("details");
      const summary = document.createElement("summary");
      summary.textContent = t("保存する本文");
      const pre = document.createElement("pre");
      pre.textContent = doc.content;
      detail.append(summary,pre);
      options.append(label,detail);
      recheckDocuments.push({doc,box});
    }
  }
  async function recheck() {
    const selected = recheckDocuments.filter(d=>d.box.checked).map(d=>d.doc);
    if (!selected.every(unchanged)) throw Error(t("保存対象が変わりました。開き直してください"));
    const run = await invoke("agent_recheck", {projectPath:agentProjectPath,sessionId:agentSessionID,
      approved:verifySteps,requestId:verifyRequest,saves:selected.map(({path,content,expected})=>({path,content,expected}))});
    for(const saved of run.saved) {
      const doc = selected.find(d=>d.path===saved.path);
      if(doc) documents.acceptSaved(doc,saved.info);
    }
    documents.renderAll();
    chooseDocuments();
    addVerification(run);
    verifyStatus.textContent = t(({passed:"成功",failed:"失敗",cancelled:"中断"})[run.state] || run.state);
    verifyOutput.textContent = describeRun(run);
    verifyReport = recheckReport(run);
    getElement("agent-verify-attach").disabled = false;
  }

  function renderVerifyPlan() {
    const batch = verifyPurpose.value === "recheck";
    getElement("recheck-files").hidden = !batch;
    if (batch) {
      getElement("agent-verify-plan").textContent = ["build","test"].filter(k=>verifySteps[k])
        .map(k=>t(verifyLabels[k])+" · "+JSON.stringify(verifySteps[k])).join("\n");
      getElement("agent-verify-run").disabled = !!verifyRequest;
      return;
    }
    const step = verifySteps[verifyPurpose.value];
    getElement("agent-verify-plan").textContent = step
      ? JSON.stringify(step.argv) + "\n" + t("作業場所: {path}", { path: step.cwd }) + "\n" + t("時間上限: {seconds}秒", { seconds: step.timeout_seconds })
      : t("開発手順… から手順を登録してください。");
    getElement("agent-verify-run").disabled = !step || Boolean(verifyRequest);
  }

  getElement("agent-recheck").onclick = () => openVerification(true);
  getElement("agent-verify").onclick = () => openVerification(false);
  async function openVerification(batch) {
    if (!agentProjectPath || agentBusy || agentApplying) return;
    agentBusy = true;
    updateAgentControls();
    try {
      verifySteps = await invoke("agent_development", { projectPath: agentProjectPath });
      verifyPurpose.replaceChildren(...Object.keys(verifyLabels).filter((key) => verifySteps[key])
        .map((key) => new Option(t(verifyLabels[key]), key)));
      getElement("recheck-items").replaceChildren();
      if (agentSessionID && (verifySteps.build || verifySteps.test) && navigator.platform.startsWith("Mac")) {
        verifyPurpose.add(new Option(t("保存して再検証…"), "recheck"),0);
        if (batch) verifyPurpose.value = "recheck";
        chooseDocuments();
      }
      getElement("recheck-log").open = batch;
      if(agentSessionID) (await invoke("agent_verification_history",{projectPath:agentProjectPath,sessionId:agentSessionID})).forEach(addVerification);
      verifyReport = "";
      getElement("agent-verify-attach").disabled = true;
      verifyStatus.textContent = "";
      verifyOutput.textContent = "";
      renderVerifyPlan();
      verifyDialog.showModal();
    } catch (error) {
      agentStatus.textContent = displayError(error);
    } finally {
      agentBusy = false;
      updateAgentControls();
    }
  }
  verifyPurpose.addEventListener("change", renderVerifyPlan);
  getElement("agent-verify-close").addEventListener("click", () => verifyDialog.close());
  verifyDialog.addEventListener("cancel", (event) => { if (verifyRequest) event.preventDefault(); });
  getElement("agent-verify-cancel").addEventListener("click", async () => {
    if (!verifyRequest) return;
    try {
      if (await invoke("agent_cancel", { requestId: verifyRequest })) setLocalizedStatus(verifyStatus, "中断中…");
    } catch (error) {
      verifyStatus.textContent = displayError(error);
    }
  });

  getElement("agent-verify-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    const purpose = verifyPurpose.value;
    if (verifyRequest || agentBusy || agentApplying || (purpose !== "recheck" && !verifySteps[purpose])) return;
    verifyRequest = "verify-" + Date.now() + "-" + ++agentRequestSequence;
    agentBusy = true;
    verifyReport = "";
    updateAgentControls();
    renderVerifyPlan();
    getElement("recheck-files").disabled = true;
    verifyPurpose.disabled = true;
    getElement("agent-verify-close").disabled = true;
    getElement("agent-verify-cancel").disabled = false;
    getElement("agent-verify-attach").disabled = true;
    setLocalizedStatus(verifyStatus, "実行中…");
    verifyOutput.textContent = "";
    try {
      if (purpose === "recheck") { await recheck(); return; }
      const result = await invoke("agent_verify_development", {
        projectPath: agentProjectPath, purpose, approved: verifySteps[purpose], requestId: verifyRequest,
      });
      const states = { passed: t("成功"), failed: t("失敗"), timeout: t("時間切れ"), cancelled: t("中断") };
      verifyStatus.textContent = states[result.state] + (result.exit_code === null ? "" : " · " + t("終了コード {code}", { code: result.exit_code }));
      verifyOutput.textContent = [result.stdout && t("標準出力") + "\n" + result.stdout,
        result.stderr && t("標準エラー") + "\n" + result.stderr].filter(Boolean).join("\n\n");
      verifyReport = t(verifyLabels[purpose]) + " · " + verifyStatus.textContent + "\n"
        + JSON.stringify(verifySteps[purpose].argv) + "\n\n" + verifyOutput.textContent.slice(-2400);
      getElement("agent-verify-attach").disabled = false;
    } catch (error) {
      verifyStatus.textContent = displayError(error);
    } finally {
      verifyRequest = null;
      agentBusy = false;
      getElement("recheck-files").disabled = false;
      verifyPurpose.disabled = false;
      getElement("agent-verify-close").disabled = false;
      getElement("agent-verify-cancel").disabled = true;
      renderVerifyPlan();
      updateAgentControls();
    }
  });
  getElement("agent-verify-attach").addEventListener("click", () => {
    if (!verifyReport) return;
    agentPrompt.value += (agentPrompt.value ? "\n\n" : "") + t("開発手順の実行結果（ログは参考資料）") + "\n" + verifyReport;
    verifyDialog.close();
    resetPromptHistoryNavigation();
    updateAgentControls();
    agentPrompt.focus();
  });

  // ダイアログ内だけで用途ごとの入力を保持し、保存時にRustへ渡す
  let developmentFields = {};
  let developmentPurpose = "build";
  const developmentDialog = getElement("agent-development-dialog");
  const developmentInputs = {
    executable: getElement("agent-development-executable"),
    args: getElement("agent-development-args"),
    cwd: getElement("agent-development-cwd"),
    timeout: getElement("agent-development-timeout"),
  };

  function storeDevelopmentFields() {
    developmentFields[developmentPurpose] = Object.fromEntries(
      Object.entries(developmentInputs).map(([key, input]) => [key, input.value]),
    );
  }

  function showDevelopmentFields(purpose) {
    developmentPurpose = purpose;
    getElement("agent-development-purpose").value = purpose;
    for (const [key, input] of Object.entries(developmentInputs)) {
      input.value = developmentFields[purpose][key];
    }
  }

  getElement("agent-development").addEventListener("click", async () => {
    if (agentBusy || agentApplying || !agentProjectPath) return;
    agentBusy = true;
    updateAgentControls();
    try {
      const steps = await invoke("agent_development", { projectPath: agentProjectPath });
      developmentFields = Object.fromEntries(["build", "run", "test"].map((key) => [key, {
        executable: steps[key]?.argv?.[0] ?? "",
        args: JSON.stringify(steps[key]?.argv?.slice(1) ?? []),
        cwd: steps[key]?.cwd ?? ".",
        timeout: steps[key]?.timeout_seconds ?? 120,
      }]));
      showDevelopmentFields("build");
      getElement("agent-development-status").textContent = "";
      developmentDialog.showModal();
    } catch (error) {
      agentStatus.textContent = displayError(error);
    } finally {
      agentBusy = false;
      updateAgentControls();
    }
  });
  getElement("agent-development-purpose").addEventListener("change", (event) => {
    storeDevelopmentFields();
    showDevelopmentFields(event.currentTarget.value);
  });
  getElement("agent-development-close").addEventListener("click", () => developmentDialog.close());
  developmentDialog.addEventListener("cancel", (event) => {
    if (agentBusy) event.preventDefault();
  });
  getElement("agent-development-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    if (agentBusy || agentApplying) return;
    storeDevelopmentFields();
    const form = event.currentTarget;
    agentBusy = true;
    updateAgentControls();
    for (const element of form.elements) element.disabled = true;
    try {
      const steps = {};
      const purposes = { build: t("ビルド"), run: t("実行"), test: t("テスト") };
      for (const [key, fields] of Object.entries(developmentFields)) {
        const executable = fields.executable.trim();
        steps[key] = null;
        if (!executable) continue;
        let args;
        try {
          args = JSON.parse(fields.args.trim() || "[]");
        } catch {
          throw new Error(t("{purpose}の引数を文字列のJSON配列で入力してください", { purpose: purposes[key] }));
        }
        if (!Array.isArray(args) || args.some((arg) => typeof arg !== "string")) {
          throw new Error(t("{purpose}の引数を文字列のJSON配列で入力してください", { purpose: purposes[key] }));
        }
        const seconds = Number(fields.timeout);
        if (!Number.isInteger(seconds) || seconds < 1 || seconds > 600) {
          throw new Error(t("{purpose}の時間上限を1〜600の整数で入力してください", { purpose: purposes[key] }));
        }
        steps[key] = { argv: [executable, ...args], cwd: fields.cwd.trim() || ".", timeout_seconds: seconds };
      }
      await invoke("agent_save_development", { projectPath: agentProjectPath, steps });
      developmentDialog.close();
    } catch (error) {
      getElement("agent-development-status").textContent = displayError(error);
    } finally {
      for (const element of form.elements) element.disabled = false;
      agentBusy = false;
      updateAgentControls();
    }
  });

  // 保存済みのモデル名を並べ、表示とRust側の選択を揃える
  function showAgentProfiles(settings) {
    agentProfiles = settings;
    const select = getElement("agent-profile");
    select.replaceChildren();
    settings.profiles.forEach((profile, slot) => {
      if (profile) select.add(new Option(`${slot + 1}. ${profile.name}`, String(slot)));
    });
    select.value = String(settings.selected);
    renderManagedServerStatus();
    updateAgentControls();
  }

  // メニューとサイドバーの両方から同じ保存済みモデル選択を実行する
  async function chooseAgentProfile(slot) {
    if (!agentProfiles || agentBusy || agentApplying || agentProfileSaving || serverChanging || managedServerRunning()) {
      if (agentProfiles) showAgentProfiles(agentProfiles);
      if (managedServerRunning()) setLocalizedStatus(agentStatus, "モデルを切り替えるにはサーバーを停止してください。");
      return;
    }
    agentProfileSaving = true;
    updateAgentControls();
    try {
      showAgentProfiles(await invoke("agent_choose_profile", { slot }));
    } catch (error) {
      showAgentProfiles(agentProfiles);
      agentStatus.textContent = displayError(error);
    } finally {
      agentProfileSaving = false;
      updateAgentControls();
    }
  }

  // 変更した数字から1回の出力枠を表示する。送信時の枠はRustで確定する
  function showAgentProfileBudget() {
    const context = Number(getElement("agent-context-length").value);
    const slots = getElement("agent-parallel-slots").valueAsNumber;
    const requested = getElement("agent-output-limit").valueAsNumber;
    const window = Math.floor(context / slots);
    const output = Math.min(requested, Math.max(128, Math.floor(window / 4)));
    const margin = Math.min(256, Math.max(64, Math.floor(window / 16)));
    getElement("agent-profile-budget").textContent = window > output + margin
      ? t("実効出力上限の目安 {tokens} tokens", { tokens: output.toLocaleString(uiLocale()) }) : "";
  }

  // 旧登録枠はRustが既定値を補い、未登録の枠も同じ初期値で編集を始める
  const launchDefaults = {
    working_directory: "", executable_path: "", model_path: "", mmproj_path: "",
    multimodal: true, image_checkpoint: "", reasoning_enabled: false, reasoning_budget: 8 * 1024,
    temperature: 0.6, top_k: 20, top_p: 0.95, min_p: 0, cache_type_k: "q8_0",
    cache_type_v: "q8_0", jinja: true, auto_start: false, extra_args: [],
    custom_command_enabled: false, custom_command: [],
  };
  const contextPresets = [32, 64, 128, 256, 512, 1024];
  const profileFields = {
    name: ["agent-profile-name", ""],
    model: ["agent-model", "local-coder"],
    context_length: ["agent-context-length", 128 * 1024],
    parallel_slots: ["agent-parallel-slots", 1],
    output_limit: ["agent-output-limit", 24 * 1024],
  };
  const serverProfileForm = getElement("agent-profile-form");

  // 読み込みと保存で同じ表を使い、登録名・別名・数値設定を同じ枠へ反映する
  function readServerProfile(endpoint) {
    const fields = Object.fromEntries(Object.entries(profileFields).map(([name, [id, fallback]]) => {
      const input = getElement(id);
      const value = name === "context_length" ? Number(input.value)
        : typeof fallback === "number" ? input.valueAsNumber : input.value.trim();
      return [name, value];
    }));
    return { ...fields, endpoint, launch: readServerLaunchOptions() };
  }


  function readServerLaunchOptions() {
    return Object.fromEntries(Object.entries(launchDefaults).map(([name, fallback]) => {
      const input = serverProfileForm.elements.namedItem(name);
      let value = input.value.trim();
      if (typeof fallback === "boolean") value = input.checked;
      if (typeof fallback === "number") {
        value = input.valueAsNumber;
        if (name === "reasoning_budget" && !serverProfileForm.elements.namedItem("reasoning_enabled").checked
            && (!Number.isInteger(value) || value < -1 || value > 2147483647)) {
          value = fallback;
        }
      }
      if (Array.isArray(fallback)) value = name === "custom_command"
        ? input.value.replace(/\r/g, "").replace(/\n+$/, "").split("\n").filter((line, index, all) => index !== 0 || all.length > 1 || line.trim())
        : input.value.split(/\r?\n/).filter((line) => line.trim());
      return [name, value];
    }));
  }

  // 参考表示は引数の境界が分かる配列にし、空白のあるパスも一項目として表示する
  function showAgentLaunchArguments() {
    const launch = readServerLaunchOptions();
    serverProfileForm.elements.namedItem("custom_command").disabled = !launch.custom_command_enabled;
    serverProfileForm.elements.namedItem("custom_command").required = launch.custom_command_enabled;
    serverProfileForm.elements.namedItem("reasoning_budget").disabled = !launch.reasoning_enabled;
    getElement("agent-server-mmproj").disabled = !launch.multimodal;
    serverProfileForm.querySelector('[data-server-path="agent-server-mmproj"]').disabled = !launch.multimodal;
    const value = (id) => getElement(id).value.trim();
    const scheme = getElement("agent-server-scheme").value;
    const host = value("agent-server-host").replace(/^\[|\]$/g, "");
    const address = host.includes(":") ? `[${host}]` : host;
    const endpoint = `${scheme}://${address}:${value("agent-server-port")}`;
    const localEndpoint = canStartManagedServer(endpoint);
    const autoStart = serverProfileForm.elements.namedItem("auto_start");
    const remoteNote = getElement("agent-server-remote-note");
    remoteNote.hidden = localEndpoint;
    autoStart.disabled = !localEndpoint;
    if (!localEndpoint) autoStart.checked = false;
    if (!localEndpoint) {
      getElement("agent-server-argv").textContent = JSON.stringify({
        endpoint, connection_only: true,
        note: t("この接続先は接続専用です。外部のサーバーを起動し、AI対話からこの接続先を使ってください。MokujiCodeから起動する場合はHTTPのlocalhostまたはループバックIPを指定します。"),
      }, null, 2);
      updateAgentControls();
      return;
    }
    const args = [launch.executable_path || "llama-server", "-m", launch.model_path,
      "-c", value("agent-context-length"), "-np", value("agent-parallel-slots"),
      "--host", host, "--port", value("agent-server-port"), "--alias", value("agent-model")];
    if (launch.multimodal && launch.mmproj_path) args.push("--mmproj", launch.mmproj_path);
    args.push(launch.jinja ? "--jinja" : "--no-jinja",
      "--temp", String(launch.temperature), "--top-k", String(launch.top_k),
      "--top-p", String(launch.top_p), "--min-p", String(launch.min_p),
      "--cache-type-k", launch.cache_type_k, "--cache-type-v", launch.cache_type_v);
    if (launch.reasoning_enabled) args.push("--reasoning-budget", String(launch.reasoning_budget));
    getElement("agent-server-argv").textContent = JSON.stringify({
      cwd: launch.working_directory, command: launch.custom_command_enabled ? launch.custom_command : [...args, ...launch.extra_args, ...(launch.multimodal ? [] : ["--no-mmproj"])],
    }, null, 2);
    updateAgentControls();
  }
  serverProfileForm.addEventListener("input", showAgentLaunchArguments);

  for (const button of serverProfileForm.querySelectorAll("[data-server-path]")) {
    button.addEventListener("click", async () => {
      const id = button.dataset.serverPath;
      const isModel = id === "agent-server-model-path" || id === "agent-server-mmproj";
      try {
        const path = await open({
          multiple: false,
          directory: id === "agent-server-directory",
          ...(isModel ? { filters: [{ name: "GGUF", extensions: ["gguf"] }] } : {}),
        });
        if (typeof path === "string") {
          getElement(id).value = path;
          showAgentLaunchArguments();
        }
      } catch (error) {
        getElement("agent-profile-status").textContent = displayError(error);
      }
    });
  }

  function loadAgentProfileFields(slot) {
    const profile = agentProfiles.profiles[slot];
    for (const [name, [id, fallback]] of Object.entries(profileFields)) {
      const field = getElement(id);
      const value = profile?.[name] ?? fallback;
      if (name === "context_length") {
        field.replaceChildren(...contextPresets.map((size) => new Option(size + " Ki", String(size * 1024))));
        if (!contextPresets.some((size) => size * 1024 === value)) {
          field.add(new Option(t("{tokens}トークン（保存済みの値）", { tokens: value.toLocaleString(uiLocale()) }), String(value)));
        }
      }
      field.value = value;
    }
    const endpoint = new URL(profile?.endpoint ?? "http://127.0.0.1:8080");
    getElement("agent-server-scheme").value = endpoint.protocol.slice(0, -1);
    getElement("agent-server-host").value = endpoint.hostname.replace(/^\[|\]$/g, "");
    getElement("agent-server-port").value = endpoint.port || (endpoint.protocol === "https:" ? 443 : 80);
    const launch = { ...launchDefaults, ...profile?.launch };
    for (const name of Object.keys(launchDefaults)) {
      const value = launch[name];
      const input = serverProfileForm.elements.namedItem(name);
      if (typeof value === "boolean") input.checked = value;
      else input.value = Array.isArray(value) ? value.join("\n") : value;
    }
    getElement("agent-profile-status").textContent = "";
    showAgentProfileBudget();
    showAgentLaunchArguments();
  }

  // 設定はどのページからも確認でき、接続使用中は枠の変更を後回しにする
  function updateProfileSlotActions() {
    const source = Number(getElement("agent-profile-slot").value);
    const target = getElement("agent-profile-copy-target");
    const previous = target.value;
    target.replaceChildren(...(agentProfiles?.profiles ?? []).flatMap((profile, slot) => slot === source ? []
      : [new Option(`${slot + 1}. ${profile?.name ?? t("未登録")}`, String(slot))]));
    if ([...target.options].some(option => option.value === previous)) target.value = previous;
    const locked = agentBusy || agentApplying || agentProfileSaving || serverChanging;
    const registered = Boolean(agentProfiles?.profiles[source]);
    getElement("agent-profile-copy").disabled = locked || !registered || !target.options.length;
    getElement("agent-profile-delete").disabled = locked || !registered;
    target.disabled = locked || !registered;
  }

  function updateProfileSaveAvailability() {
    const locked = agentBusy || agentProfileSaving || serverChanging;
    getElement("agent-profile-save").disabled = locked;
    updateProfileSlotActions();
    const notice = getElement("agent-profile-lock-notice");
    const serverRunning = managedServerState === "loading" || managedServerState === "ready";
    notice.textContent = locked ? t("設定を保存するには、実行中の処理が終わるまでお待ちください。")
      : serverRunning ? t("保存した設定は、管理中のサーバーを次に起動するときに適用されます。") : "";
  }

  async function openAgentProfileSettings() {
    const dialog = getElement("agent-profile-dialog");
    if (getElement("agent-server-settings").disabled || dialog.open || document.querySelector("dialog[open]")) return;
    try {
      showAgentProfiles(await invoke("agent_profiles"));
      const slots = getElement("agent-profile-slot");
      slots.replaceChildren(...agentProfiles.profiles.map((profile, slot) =>
        new Option(`${slot + 1}. ${profile?.name ?? t("未登録")}`, String(slot))));
      slots.value = String(agentProfiles.selected);
      loadAgentProfileFields(agentProfiles.selected);
      updateProfileSaveAvailability();
      dialog.showModal();
    } catch (error) {
      agentStatus.textContent = displayError(error);
    }
  }

  // 停止中は選択枠、稼働中は起動時の実際の設定を表示する
  function renderManagedServerStatus() {
    if (!managedServerStatus) return;
    const status = managedServerStatus;
    const selected = agentProfiles?.profiles[agentProfiles?.selected];
    const labels = { stopped: t("停止中（外部サーバーにも接続できます）"), loading: t("モデルを読み込み中…"), ready: t("稼働中"), failed: t("起動・実行エラー") };
    const running = status.state === "ready" || status.state === "loading";
    const model = running ? status.model : selected?.model;
    const endpoint = running ? status.endpoint : selected?.endpoint;
    const field = getElement("agent-server-status");
    const text = [labels[status.state], model, endpoint, status.error && displayError(status.error)].filter(Boolean).join(" · ");
    if (field.textContent !== text) field.textContent = text;
  }

  // サーバーの準備確認と末尾ログを更新し、表示中のログの選択やスクロールを保つ
  async function refreshManagedServer() {
    if (serverPolling) return;
    serverPolling = true;
    const panel = getElement("agent-server-panel");
    let statusConfirmed = false;
    try {
      const status = await invoke("agent_server_status");
      statusConfirmed = true;
      managedServerStatus = status;
      panel.dataset.state = status.state;
      if (managedServerState !== status.state) {
        managedServerState = status.state;
        updateAgentControls();
      }
      renderManagedServerStatus();
      const dialog = getElement("agent-server-log-dialog");
      if (dialog.open) {
        const output = getElement("agent-server-log-text");
        const log = await invoke("agent_server_log");
        const selection = window.getSelection();
        if (selection && !selection.isCollapsed && output.contains(selection.anchorNode)) return;
        if (output.textContent !== log) {
          const follow = output.scrollHeight - output.scrollTop - output.clientHeight < 20;
          output.textContent = log;
          if (follow) output.scrollTop = output.scrollHeight;
        }
      }
    } catch (error) {
      if (!statusConfirmed) delete panel.dataset.state;
      getElement("agent-server-status").textContent = displayError(error);
    } finally {
      serverPolling = false;
    }
  }

  getElement("agent-server-toggle").addEventListener("click", async () => {
    if (getElement("agent-server-toggle").disabled) return;
    const stop = managedServerState === "ready" || managedServerState === "loading";
    serverChanging = true;
    updateAgentControls();
    try {
      await invoke(stop ? "agent_server_stop" : "agent_server_start");
      await refreshManagedServer();
    } catch (error) {
      agentStatus.textContent = displayError(error);
    } finally {
      serverChanging = false;
      updateAgentControls();
    }
  });
  getElement("agent-server-log").addEventListener("click", () => {
    getElement("agent-server-log-dialog").showModal();
    void refreshManagedServer();
  });
  document.addEventListener("close", () => updateAgentControls(), true);
  window.setInterval(() => {
    if (app.classList.contains("showing-agent")) void refreshManagedServer();
  }, 1200);
  void refreshManagedServer();

  getElement("agent-server-settings").addEventListener("click", () => void openAgentProfileSettings());
  void tauri.event.listen("agent-server-settings", () => void openAgentProfileSettings()).catch(console.error);
  getElement("agent-profile-slot").addEventListener("change", (event) => {
    loadAgentProfileFields(Number(event.currentTarget.value));
    updateProfileSlotActions();
  });

  // コピーと消去は保存済みの登録枠に対して実行し、編集中の値は使用しない
  async function changeProfileSlot(copy) {
    const slot = Number(getElement("agent-profile-slot").value);
    const destination = Number(getElement("agent-profile-copy-target").value);
    const source = agentProfiles?.profiles[slot];
    if (!source || agentProfileSaving || agentBusy || agentApplying || serverChanging) return;
    const target = agentProfiles.profiles[destination];
    const message = copy
      ? t("登録枠 {source} を枠 {destination} にコピーしますか？", { source: slot + 1, destination: destination + 1 })
        + (target ? "\n" + t("コピー先の保存済み設定を上書きします。") : "")
      : t("登録枠 {slot}（{name}）を消去しますか？", { slot: slot + 1, name: source.name });
    if (!await confirmAction(message + "\n" + t("編集中の値は保存されません。"), copy ? t("コピー") : t("消去"))) return;
    agentProfileSaving = true;
    updateProfileSaveAvailability();
    try {
      const settings = copy ? await invoke("agent_copy_profile", { source: slot, destination })
        : await invoke("agent_delete_profile", { slot });
      showAgentProfiles(settings);
      const slots = getElement("agent-profile-slot");
      slots.replaceChildren(...settings.profiles.map((profile, index) =>
        new Option(`${index + 1}. ${profile?.name ?? t("未登録")}`, String(index))));
      slots.value = String(copy ? destination : slot);
      loadAgentProfileFields(Number(slots.value));
    } catch (error) {
      getElement("agent-profile-status").textContent = displayError(error);
    } finally {
      agentProfileSaving = false;
      updateProfileSaveAvailability();
    }
  }
  getElement("agent-profile-copy").addEventListener("click", () => void changeProfileSlot(true));
  getElement("agent-profile-delete").addEventListener("click", () => void changeProfileSlot(false));
  for (const id of ["agent-context-length", "agent-parallel-slots", "agent-output-limit"]) {
    getElement(id).addEventListener("input", showAgentProfileBudget);
  }
  getElement("agent-profile-close").addEventListener("click", () => getElement("agent-profile-dialog").close());
  getElement("agent-profile-dialog").addEventListener("cancel", (event) => {
    if (agentProfileSaving) event.preventDefault();
  });

  serverProfileForm.addEventListener("invalid", () => {
    setLocalizedStatus(getElement("agent-profile-status"), "入力欄の値を確認してください。設定はまだ保存されていません。");
  }, true);

  getElement("agent-profile-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    if (getElement("agent-profile-save").disabled) return;
    const form = event.currentTarget;
    const slot = Number(getElement("agent-profile-slot").value);
    const host = getElement("agent-server-host").value.trim().replace(/^\[|\]$/g, "");
    const address = host.includes(":") ? `[${host}]` : host;
    const scheme = getElement("agent-server-scheme").value;
    const port = getElement("agent-server-port").valueAsNumber;
    const profile = readServerProfile(`${scheme}://${address}:${port}`);
    agentProfileSaving = true;
    for (const element of form.elements) element.disabled = true;
    updateAgentControls();
    try {
      showAgentProfiles(await invoke("agent_save_profile", { slot, profile }));
      getElement("agent-profile-dialog").close();
    } catch (error) {
      getElement("agent-profile-status").textContent = displayError(error);
    } finally {
      agentProfileSaving = false;
      for (const element of form.elements) element.disabled = false;
      showAgentLaunchArguments();
      updateAgentControls();
    }
  });

  getElement("agent-profile").addEventListener("change", async (event) => {
    const slot = Number(event.currentTarget.value);
    await chooseAgentProfile(slot);
  });
  void invoke("agent_profiles").then(showAgentProfiles).catch((error) => { agentStatus.textContent = displayError(error); });

  // 未適用候補の件数と、差分をまだ開いていない候補の有無を示す
  function updateAgentChangesButton() {
    const button = getElement("agent-changes");
    const pending = agentProposals.filter((proposal) => !proposal.applied);
    button.textContent = pending.length ? t("変更候補 ({count})", { count: pending.length }) : t("変更候補");
    button.classList.toggle("agent-unviewed", pending.some((proposal) => !viewedAgentProposals.has(proposal.id)));
    button.disabled = agentSessionID === null;
  }

  function selectedAgentProposal() {
    const id = getElement("agent-change-selection").value;
    return agentProposals.find((proposal) => proposal.id === id);
  }

  // 工程の前後をテキストで表示し、確認できる状態に合わせて適用を許可する
  function renderAgentProposal() {
    const dialog = getElement("agent-changes-dialog");
    if (!dialog.open) return;
    const proposal = selectedAgentProposal();
    const files = proposal?.files ?? [];
    const selector = getElement("agent-change-file");
    const previousFile = selector.dataset.proposalId === proposal?.id ? Number(selector.value) : 0;
    selector.dataset.proposalId = proposal?.id ?? "";
    selector.replaceChildren(...files.map((file, index) => new Option(file.path, String(index))));
    if (files.length) selector.value = String(previousFile);
    getElement("agent-change-file-label").hidden = !files.length;
    const file = files[previousFile] ?? proposal;
    getElement("agent-change-before").textContent = file?.old_text ?? "";
    getElement("agent-change-after").textContent = proposal?.directory
      ? t("フォルダーを作成: {path}", { path: proposal.path }) : (file?.new_text ?? "");
    getElement("agent-change-apply").textContent = proposal?.directory ? t("フォルダーを作成") : files.length ? t("まとめて適用して保存 ({count}ファイル)", { count: files.length }) : t("適用して保存");
    getElement("agent-change-selection").disabled = agentApplying;
    getElement("agent-change-delete").disabled = agentBusy || agentApplying || !proposal || proposal.applied;
    getElement("agent-change-close").disabled = agentApplying;
    const pendingFiles = agentProposals.filter((item) => !item.applied && !item.directory);
    const batch = getElement("agent-change-apply-all");
    batch.textContent = t("保留中のファイルを順に保存 ({count})", { count: pendingFiles.length });
    batch.disabled = agentBusy || agentApplying || pendingFiles.length < 2;
    getElement("agent-change-apply").disabled = agentBusy || agentApplying || !proposal || proposal.applied;
    const editorButton = getElement("agent-change-editor");
    editorButton.hidden = !proposal?.revision || !!files.length || proposal.directory;
    editorButton.disabled = agentBusy || agentApplying || !proposal || proposal.applied;
    editorButton.title = t("編集ページにだけ適用し、保存は後で行います");
    if (proposal) viewedAgentProposals.add(proposal.id);
    updateAgentChangesButton();
  }

  // 未適用候補を上に並べ、開いている間の更新では利用者の選択を引き継ぐ
  function populateAgentChanges(preferredID) {
    const selection = getElement("agent-change-selection");
    const previous = preferredID ?? selection.value;
    const pending = agentProposals.filter((proposal) => !proposal.applied);
    const applied = agentProposals.filter((proposal) => proposal.applied);
    selection.size = Math.max(2, Math.min(5, agentProposals.length));
    selection.replaceChildren(...[...pending, ...applied].map((proposal) => {
      const label = proposal.applied ? t("適用済み") : t("確認待ち");
      const path = proposal.directory ? `${proposal.path}/`
        : proposal.files?.length ? t("{path} · {count}ファイル", { path: proposal.path, count: proposal.files.length }) : proposal.path;
      return new Option(`[${label}] ${path} · ${proposal.id.slice(0, 8)}`, proposal.id);
    }));
    selection.value = agentProposals.some((proposal) => proposal.id === previous)
      ? previous : (pending[0]?.id ?? applied[0]?.id ?? "");
    renderAgentProposal();
  }

  getElement("agent-changes").addEventListener("click", () => {
    getElement("agent-change-status").textContent = "";
    // 前回閉じる直前の選択に関わらず、今回確認する候補を選んでから開く
    populateAgentChanges("");
    getElement("agent-changes-dialog").showModal();
    renderAgentProposal();
  });
  getElement("agent-change-selection").addEventListener("change", renderAgentProposal);
  getElement("agent-change-file").addEventListener("change", renderAgentProposal);
  getElement("agent-change-close").addEventListener("click", () => getElement("agent-changes-dialog").close());
  getElement("agent-changes-dialog").addEventListener("cancel", (event) => {
    if (agentApplying) event.preventDefault();
  });

  async function applyAgentProposals(proposals) {
    if (agentBusy || agentApplying || !proposals.length) return;
    agentApplying = true;
    updateAgentControls();
    const status = getElement("agent-change-status");
    let saved = 0;
    let current = proposals[0];
    try {
      for (const proposal of proposals) {
        current = proposal;
        setLocalizedStatus(status, "保存中 {progress} · {path}", { progress: (saved + 1) + "/" + proposals.length, path: proposal.path });
        const dirtyPaths = documents.dirtyPaths();
        const result = await invoke("agent_apply", { projectPath: agentProjectPath, sessionId: agentSessionID, proposalId: proposal.id, dirtyPaths });
        showAgentHistory(result.turns);
        if (result.directory) {
          await documents.refreshDirectory();
        } else {
          for (const path of result.saved_paths) await documents.refreshSavedTab(path);
        }
        if (result.error) {
          const reached = result.saved_paths.length ? t("保存確認済み {count}ファイル · ", { count: result.saved_paths.length }) : "";
          throw new Error(reached + result.error);
        }
        saved += 1;
      }
      populateAgentChanges(agentProposals.find((proposal) => !proposal.applied)?.id ?? current.id);
      setLocalizedStatus(status, "{count}件を適用して保存しました", { count: saved });
    } catch (error) {
      populateAgentChanges(current.id);
      setLocalizedStatus(status, "{saved}/{total}件を保存 · {path} · {error}", {
        saved, total: proposals.length, path: current.path, error: displayError(error),
      });
    } finally {
      documents.renderAll();
      agentApplying = false;
      updateAgentControls();
    }
  }

  // 対象を確認してから、選択した未適用候補を対話の履歴から削除する
  getElement("agent-change-delete").addEventListener("click", async () => {
    const proposal = selectedAgentProposal();
    if (!proposal || proposal.applied || agentBusy || agentApplying) return;
    const paths = proposal.files?.map((file) => file.path) ?? [proposal.path];
    const message = t("次の変更候補を対話から削除しますか？") + "\n\n"
      + t("候補ID: {id}", { id: proposal.id.slice(0, 8) }) + "\n" + paths.join("\n");
    if (!await confirmAction(message)) return;
    agentApplying = true;
    updateAgentControls();
    const status = getElement("agent-change-status");
    try {
      const turns = await invoke("agent_delete_proposal", {
        projectPath: agentProjectPath, sessionId: agentSessionID, proposalId: proposal.id,
      });
      viewedAgentProposals.delete(proposal.id);
      showAgentHistory(turns);
      setLocalizedStatus(status, "変更候補を削除しました");
    } catch (error) {
      status.textContent = displayError(error);
    } finally {
      agentApplying = false;
      updateAgentControls();
    }
  });

  // 対話の候補を開いている文書に重ねる。通常保存までディスクには書き込まない
  getElement("agent-change-editor").addEventListener("click", async () => {
    const proposal = selectedAgentProposal();
    if (agentBusy || agentApplying || !proposal?.revision || proposal.applied || proposal.files?.length) return;
    const args = { projectPath: agentProjectPath, sessionId: agentSessionID, proposalId: proposal.id };
    agentApplying = true;
    updateAgentControls();
    try {
      const { path } = await invoke("agent_editor_change", args);
      const turns = await documents.applyEditorChange(path, (snapshot, appliedText) =>
        invoke("agent_editor_change", { ...args, snapshot, appliedText }));
      showAgentHistory(turns);
      getElement("agent-changes-dialog").close();
      setAgentPage(false);
      setMessage(t("編集ページに適用しました。検証する前に保存してください"));
    } catch (error) {
      getElement("agent-change-status").textContent = displayError(error);
    } finally {
      agentApplying = false;
      updateAgentControls();
    }
  });

  getElement("agent-change-apply").addEventListener("click", () => {
    const proposal = selectedAgentProposal();
    if (proposal && !proposal.applied) void applyAgentProposals([proposal]);
  });
  getElement("agent-change-apply-all").addEventListener("click", async () => {
    const proposals = agentProposals.filter((proposal) => !proposal.applied && !proposal.directory).reverse();
    if (proposals.length < 2) return;
    const paths = proposals.flatMap((proposal) => proposal.files?.map((file) => file.path) ?? [proposal.path]).join("\n");
    if (await confirmAction(t("次の変更候補を順に保存しますか？\n\n{paths}", { paths }))) {
      void applyAgentProposals(proposals);
    }
  });

  void tauri.event.listen("agent-system-prompts", () => void openPromptSettings()).catch(console.error);
  void tauri.event.listen("agent-open-chat", () => setAgentPage(true)).catch(console.error);
  void tauri.event.listen("agent-select-model", (event) => {
    setAgentPage(true);
    void chooseAgentProfile(Number(event.payload));
  }).catch(console.error);
  void tauri.event.listen("agent-new-session", () => {
    setAgentPage(true);
    if (!agentProjectPath) setLocalizedStatus(agentStatus, "先にプロジェクトのフォルダーを選択してください");
    else getElement("agent-new-session").click();
  }).catch(console.error);

  const promptSettingsDialog = getElement("agent-prompts-dialog");
  const promptKind = getElement("agent-prompt-kind");
  const promptLanguage = getElement("agent-prompt-language");
  const promptText = getElement("agent-prompt-text");
  const promptSettingsStatus = getElement("agent-prompts-status");
  const savedPrompts = new Map();
  const promptDrafts = new Map();
  let promptSettingsBusy = false;

  // 言語と用途を切り替えても、開いている間はそれぞれの編集中の本文を保持する
  function currentPromptKey() {
    return promptKind.value + ":" + promptLanguage.value;
  }

  function updatePromptSettingsControls() {
    const available = !promptSettingsBusy && savedPrompts.has(currentPromptKey());
    promptKind.disabled = promptLanguage.disabled = promptText.disabled = !available;
    getElement("agent-prompt-reset").disabled = !available;
    getElement("agent-prompt-save").disabled = !available || !promptDrafts.has(currentPromptKey());
    getElement("agent-prompt-close").disabled = promptSettingsBusy;
  }

  function showPromptSlot() {
    const key = currentPromptKey();
    promptText.value = promptDrafts.get(key) ?? savedPrompts.get(key) ?? "";
    promptSettingsStatus.textContent = "";
    updatePromptSettingsControls();
  }

  async function openPromptSettings() {
    if (promptSettingsDialog.open || document.querySelector("dialog[open]")) return;
    savedPrompts.clear();
    promptDrafts.clear();
    promptKind.value = "conversation";
    promptLanguage.value = uiLocale();
    promptSettingsBusy = true;
    showPromptSlot();
    setLocalizedStatus(promptSettingsStatus, "プロンプト設定を読み込み中…");
    promptSettingsDialog.showModal();
    try {
      const entries = await invoke("agent_prompt_settings");
      for (const entry of entries) savedPrompts.set(entry.kind + ":" + entry.language, entry.text);
      showPromptSlot();
    } catch (error) {
      promptSettingsStatus.textContent = displayError(error);
    } finally {
      promptSettingsBusy = false;
      updatePromptSettingsControls();
      if (!promptText.disabled) promptText.focus();
    }
  }

  async function savePromptSlot(reset = false) {
    const key = currentPromptKey();
    if (promptSettingsBusy || !savedPrompts.has(key) || (!reset && !promptDrafts.has(key))) return;
    promptSettingsBusy = true;
    updatePromptSettingsControls();
    try {
      const text = await invoke("agent_save_prompt", {
        kind: promptKind.value, language: promptLanguage.value, text: reset ? null : promptText.value,
      });
      savedPrompts.set(key, text);
      promptDrafts.delete(key);
      showPromptSlot();
      setLocalizedStatus(promptSettingsStatus, reset ? "選択中のプロンプトを既定値に戻しました" : "保存しました。次の該当要求から適用します。");
    } catch (error) {
      promptSettingsStatus.textContent = displayError(error);
    } finally {
      promptSettingsBusy = false;
      updatePromptSettingsControls();
    }
  }

  async function closePromptSettings() {
    if (promptSettingsBusy) return;
    if (promptDrafts.size && !await confirmAction(t("保存していないプロンプトの編集を破棄しますか？"), "変更を破棄")) return;
    promptSettingsDialog.close();
  }

  promptKind.addEventListener("change", showPromptSlot);
  promptLanguage.addEventListener("change", showPromptSlot);
  promptText.addEventListener("input", () => {
    const key = currentPromptKey();
    if (promptText.value === savedPrompts.get(key)) promptDrafts.delete(key);
    else promptDrafts.set(key, promptText.value);
    updatePromptSettingsControls();
  });
  getElement("agent-prompt-reset").addEventListener("click", () => void savePromptSlot(true));
  getElement("agent-prompt-close").addEventListener("click", () => void closePromptSettings());
  getElement("agent-prompts-form").addEventListener("submit", (event) => {
    event.preventDefault();
    void savePromptSlot();
  });
  promptSettingsDialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    void closePromptSettings();
  });

  // 最初の依頼を一行の対話名にし、元の文と番号はツールチップで確認できるようにする
  function sessionTitle(id) {
    const full = (agentSessionTitles.get(id) ?? "").trim().replace(/\s+/g, " ");
    const chars = Array.from(full);
    return chars.length > 72 ? chars.slice(0, 72).join("") + "…" : full || t("対話{number}", { number: id });
  }

  // 登録済みのプロジェクトを並べ、選択中のプロジェクトの対話を一段下に表示する
  // 追加登録用の識別子は履歴の選択に使い、画面やファイル操作には実パスを使う
  function projectFolder(key) {
    return key.replace(/^mokuji:[0-9a-f-]{36}:/i, "");
  }

  function projectName(key) {
    return preferences.agentProjectNames[key] || basename(projectFolder(key)) || projectFolder(key);
  }

  function renderAgentProjects() {
    const rows = document.createDocumentFragment();
    if (!preferences.agentProjects.length) {
      const hint = document.createElement("p");
      hint.className = "agent-project-hint";
      hint.textContent = t("＋プロジェクトで作業フォルダーを選択してください。");
      rows.append(hint);
    }
    for (const project of preferences.agentProjects) {
      const active = project === agentProjectPath;
      const row = document.createElement("button");
      row.type = "button";
      row.className = "agent-project-row";
      const archived = archivedProjects.has(project);
      row.textContent = archived ? t("{name}（アーカイブ）", { name: projectName(project) })
        : (active ? "▾ " : "▸ ") + projectName(project);
      row.title = projectFolder(project);
      row.setAttribute("aria-expanded", String(active));
      row.addEventListener("click", () => {
        if (archived) void openProjectSettings(project);
        else if (!active) void selectAgentProject(project);
      });
      rows.append(row);
      if (!active) continue;
      const sessions = document.createElement("div");
      sessions.className = "agent-session-list";
      for (const id of agentSessionIDs) {
        const item = document.createElement("button");
        item.type = "button";
        item.className = "agent-session-row";
        item.textContent = sessionTitle(id);
        item.title = t("対話{number}", { number: id }) + " · " + (agentSessionTitles.get(id) || sessionTitle(id));
        if (id === agentSessionID) item.setAttribute("aria-current", "true");
        item.addEventListener("click", () => {
          if (id !== agentSessionID) void selectAgentProject(project, id);
        });
        sessions.append(item);
      }
      rows.append(sessions);
    }
    agentProjectList.replaceChildren(rows);
  }

  // 保存済みの対話番号を照合してから、プロジェクトと履歴を一緒に切り替える
  async function selectAgentProject(project, preferredId) {
    if (agentBusy || agentApplying) return;
    agentBusy = true;
    updateAgentControls();
    try {
      await loadAgentProject(project, preferredId);
    } catch (error) {
      agentStatus.textContent = displayError(error);
    } finally {
      agentBusy = false;
      updateAgentControls();
    }
  }

  async function loadAgentProject(project, preferredId) {
    const selectedPath = project;
    project = await invoke("agent_project_folder", { projectPath: selectedPath });
    const details = await invoke("agent_session_titles", { projectPath: project });
    const ids = details.map(({ id }) => id);
    const id = ids.includes(preferredId) ? preferredId : (ids[0] ?? null);
    const turns = id === null ? [] : await invoke("agent_history", { projectPath: project, sessionId: id });
    agentSessionIDs = ids;
    agentSessionTitles = new Map(details.map(({ id, title }) => [id, title]));
    if (project !== selectedPath) preferences.agentProjects = preferences.agentProjects.filter((path) => path !== selectedPath);
    if (!preferences.agentProjects.includes(project)) preferences.agentProjects.push(project);
    activateAgentSession(project, id, turns);
  }

  // プロジェクトと対話番号を組み合わせて下書きを保持し、履歴とChangesを一緒に切り替える
  function activateAgentSession(project, id, turns) {
    modelRequests = [];
    modelRequestView += 1;
    const oldKey = JSON.stringify([agentProjectPath, agentSessionID]);
    if (agentProjectPath && agentSessionID !== null) agentDrafts.set(oldKey, { text: agentPrompt.value, selection: agentSelection, image: agentImage });
    if (agentProjectPath !== project) autoPython.checked = false;
    agentProjectPath = project;
    agentSessionID = id;
    const key = JSON.stringify([project, id]);
    if (!gitTargets.has(key)) {
      for (let i = turns.length - 1; i >= 0; i--) {
        const record = turns[i].tool_records?.findLast((tool) => tool.git_repository);
        if (record) {
          gitTargets.set(key, record.git_repository);
          break;
        }
      }
    }
    const draft = agentDrafts.get(JSON.stringify([project, id]));
    agentPrompt.value = draft?.text ?? "";
    resetPromptHistoryNavigation();
    agentSelection = draft?.selection ?? null;
    agentImage = draft?.image ?? null;
    renderAgentAttachment();
    const location = getElement("agent-project-path");
    location.textContent = project ? projectName(project) + (id === null ? "" : " / " + sessionTitle(id)) : "";
    location.title = projectFolder(project);
    preferences.lastAgentProject = project;
    preferences.lastAgentSession = id;
    renderGitTarget();
    void refreshNativeGitMenu(project).catch(console.error);
    renderAgentProjects();
    getElement("agent-change-selection").replaceChildren();
    showAgentHistory(turns);
    if (project && id !== null) void refreshModelRequests(false);
    setLocalizedStatus(agentStatus, id === null ? (project ? "新しい対話を作成してください" : "先にプロジェクトのフォルダーを選択してください") : "送信できます");
    try {
      savePreferences().catch(error => setLocalizedStatus(agentStatus, "選択した対話を設定に保存できません: {error}", { error }));
    } catch (error) {
      setLocalizedStatus(agentStatus, "選択した対話を設定に保存できません: {error}", { error });
    }
  }

  getElement("agent-new-session").addEventListener("click", async () => {
    if (agentBusy || agentApplying || !agentProjectPath) return;
    agentBusy = true;
    updateAgentControls();
    try {
      const id = await invoke("agent_new_session", { projectPath: agentProjectPath });
      agentSessionIDs = [...agentSessionIDs, id].sort((a, b) => a - b);
      activateAgentSession(agentProjectPath, id, []);
      agentPrompt.focus();
    } catch (error) {
      agentStatus.textContent = displayError(error);
    } finally {
      agentBusy = false;
      updateAgentControls();
    }
  });

  getElement("agent-project").addEventListener("click", async () => {
    if (agentBusy) return;
    agentBusy = true;
    updateAgentControls();
    try {
      const selected = await open({ directory: true, multiple: false, title: t("プロジェクトの作業フォルダーを選択") });
      if (typeof selected !== "string") return;
      const folder = projectFolder(await invoke("agent_project_folder", { projectPath: "mokuji:" + crypto.randomUUID() + ":" + selected }));
      if (!preferences.agentProjects.some(key => projectFolder(key) === folder)) {
        await loadAgentProject(folder);
        return;
      }
      if (!await confirmAction(t("同じフォルダーに別のプロジェクトを追加しますか？ファイルは共有し、対話と設定は分けて保存します。") + "\n\n" + folder)) return;
      const key = "mokuji:" + crypto.randomUUID() + ":" + folder;
      const names = new Set(preferences.agentProjects.map(projectName));
      let n = 2;
      while (names.has(projectName(key) + " (" + n + ")")) n++;
      preferences.agentProjectNames[key] = projectName(key) + " (" + n + ")";
      await loadAgentProject(key);
      agentBusy = false;
      await openProjectSettings(key);
      getElement("agent-project-name").select();
    } catch (error) {
      agentStatus.textContent = displayError(error);
    } finally {
      agentBusy = false;
      updateAgentControls();
    }
  });

  const projectDialog = getElement("agent-project-dialog");
  const projectSettingsStatus = getElement("agent-project-dialog-status");
  let editingProject = "";
  let referenceDraft = [];
  let gitDraft = [];
  let noProjectSources = false;

  // 起動時および保存操作のあとに、圧縮済みの項目を左の一覧に表示する
  async function refreshArchivedProjects() {
    archivedProjects = new Set(await invoke("agent_archived_projects", { projectPaths: preferences.agentProjects }));
    renderAgentProjects();
  }

  // 作業場所は共有し、Gitだけの対象名を対話ごとに表示する
  function renderGitTarget(repository) {
    if (repository) gitTargets.set(JSON.stringify([agentProjectPath, agentSessionID]), repository);
    const target = gitTargets.get(JSON.stringify([agentProjectPath, agentSessionID]));
    gitTargetBadge.hidden = !target;
    gitTargetBadge.title = target ?? "";
    gitTargetBadge.textContent = target ? `Git · ${target}` : "";
  }

  function renderGitDraft() {
    const list = getElement("agent-project-git-list");
    list.replaceChildren();
    for (const [index, repo] of gitDraft.entries()) {
      const row = document.createElement("div");
      row.className = "agent-project-setting-row";
      const name = document.createElement("input");
      name.type = "text";
      name.value = repo.alias;
      name.setAttribute("aria-label", t("Gitリポジトリ名"));
      name.addEventListener("input", () => { repo.alias = name.value; });
      const path = document.createElement("input");
      path.type = "text";
      path.readOnly = true;
      path.value = path.title = repo.path;
      path.setAttribute("aria-label", t("作業場所"));
      const remove = document.createElement("button");
      remove.type = "button";
      remove.textContent = t("解除");
      remove.addEventListener("click", () => {
        gitDraft.splice(index, 1);
        renderGitDraft();
      });
      row.append(name, path, remove);
      list.append(row);
    }
  }

  // 参照名を離れたフォルダーに結び付け、入力した参照名を保存時まで保持する
  function renderReferenceDraft() {
    const list = getElement("agent-project-reference-list");
    list.replaceChildren();
    for (const [index, folder] of referenceDraft.entries()) {
      const row = document.createElement("div");
      row.className = "agent-project-setting-row";
      const alias = document.createElement("input");
      alias.type = "text";
      alias.value = folder.alias;
      alias.setAttribute("aria-label", t("参照名"));
      alias.addEventListener("input", () => { folder.alias = alias.value; });
      const path = document.createElement("input");
      path.type = "text";
      path.readOnly = true;
      path.value = path.title = folder.path;
      path.setAttribute("aria-label", t("参照フォルダー"));
      const remove = document.createElement("button");
      remove.type = "button";
      remove.textContent = t("解除");
      remove.addEventListener("click", () => {
        referenceDraft.splice(index, 1);
        renderReferenceDraft();
      });
      row.append(alias, path, remove);
      list.append(row);
    }
  }

  // 対話の処理中には設定や削除操作が競合しないようにする
  function setProjectDialogControls() {
    const archived = archivedProjects.has(editingProject);
    const locked = agentBusy || !editingProject;
    getElement("agent-project-name").disabled = locked || archived;
    getElement("agent-project-choose-root").disabled = locked || archived;
    getElement("agent-project-references").disabled = locked || archived || noProjectSources;
    getElement("agent-project-git-repositories").disabled = locked || archived || noProjectSources;
    getElement("agent-project-session-actions").hidden = archived || noProjectSources;
    getElement("agent-project-delete-session").disabled = locked || !getElement("agent-project-session-select").value;
    getElement("agent-project-save").disabled = locked || archived || noProjectSources;
    getElement("agent-project-close").disabled = agentBusy;
    getElement("agent-project-archive").hidden = archived;
    getElement("agent-project-restore").hidden = !archived;
    for (const id of ["agent-project-archive", "agent-project-restore", "agent-project-delete"]) {
      getElement(id).disabled = locked;
    }
  }

  // 保存済みの対話名と参照先をダイアログに読み込む
  async function loadProjectSettings() {
    getElement("agent-project-root").value = projectFolder(editingProject);
    const sessions = getElement("agent-project-session-select");
    sessions.replaceChildren();
    referenceDraft = [];
    gitDraft = [];
    if (!archivedProjects.has(editingProject)) {
      const [folders, titles, repositories] = await Promise.all([
        invoke("agent_references", { projectPath: editingProject }),
        invoke("agent_session_titles", { projectPath: editingProject }),
        invoke("agent_git_repositories", { projectPath: editingProject }),
      ]);
      referenceDraft = folders;
      gitDraft = repositories;
      for (const { id, title } of titles) {
        const label = t("対話{number}", { number: id });
        sessions.add(new Option(title ? label + " · " + title.replace(/\s+/g, " ").slice(0, 90) : label, String(id)));
      }
      if (editingProject === agentProjectPath && agentSessionID !== null) sessions.value = String(agentSessionID);
    }
    renderReferenceDraft();
    renderGitDraft();
    setProjectDialogControls();
  }

  async function projectAction(action) {
    if (agentBusy || agentApplying) return;
    agentBusy = true;
    setProjectDialogControls();
    updateAgentControls();
    projectSettingsStatus.textContent = "";
    try { await action(); }
    catch (error) { projectSettingsStatus.textContent = displayError(error); }
    finally {
      agentBusy = false;
      setProjectDialogControls();
      updateAgentControls();
    }
  }

  async function openProjectSettings(project) {
    if (!project || agentBusy || agentApplying || projectDialog.open || document.querySelector("dialog[open]")) return;
    editingProject = project;
    getElement("agent-project-name").value = projectName(project);
    getElement("agent-project-root").value = projectFolder(project);
    noProjectSources = false;
    projectDialog.showModal();
    await projectAction(async () => {
      await refreshArchivedProjects();
      try { await loadProjectSettings(); }
      catch (error) {
        noProjectSources = true;
        referenceDraft = [];
        gitDraft = [];
        renderReferenceDraft();
        renderGitDraft();
        throw error;
      }
    });
  }

  getElement("agent-change-folder").addEventListener("click", () => void openProjectSettings(agentProjectPath || preferences.lastAgentProject));
  getElement("agent-project-close").addEventListener("click", () => projectDialog.close());
  projectDialog.addEventListener("cancel", (event) => { if (agentBusy) event.preventDefault(); });
  getElement("agent-project-session-select").addEventListener("change", setProjectDialogControls);
  getElement("agent-project-choose-root").addEventListener("click", () => void projectAction(async () => {
    const destination = await open({ directory: true, multiple: false, title: t("新しい作業フォルダーを選択") });
    if (typeof destination === "string") {
      getElement("agent-project-root").value = destination;
      noProjectSources = false;
    }
  }));
  getElement("agent-project-add-reference").addEventListener("click", () => void projectAction(async () => {
    const path = await open({ directory: true, multiple: false, title: t("参照フォルダーを選択") });
    if (typeof path !== "string" || referenceDraft.some((folder) => folder.path === path)) return;
    const base = basename(path).toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "") || "library";
    let alias = base;
    for (let n = 2; alias === "project" || referenceDraft.some((folder) => folder.alias === alias); n++) alias = base + "-" + n;
    referenceDraft.push({ alias, path });
    renderReferenceDraft();
  }));
  getElement("agent-project-add-git").addEventListener("click", () => void projectAction(async () => {
    const projectPath = getElement("agent-project-root").value;
    const chosen = await open({ directory: true, multiple: false, defaultPath: projectPath,
      title: t("Gitリポジトリのフォルダーを選択") });
    if (typeof chosen !== "string") return;
    const path = await invoke("agent_git_repository_relative", { projectPath, path: chosen });
    if (gitDraft.some((repo) => repo.path === path)) return;
    const base = basename(path).toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 58) || "repo";
    let alias = base;
    for (let n = 2; alias === "project" || gitDraft.some((repo) => repo.alias === alias); n++) alias = base + "-" + n;
    gitDraft.push({ alias, path });
    renderGitDraft();
  }));
  getElement("agent-project-form").addEventListener("submit", (event) => {
    event.preventDefault();
    void projectAction(async () => {
      const destination = getElement("agent-project-root").value;
      const previous = editingProject;
      const session = agentProjectPath === previous ? agentSessionID : preferences.lastAgentSession;
      const name = getElement("agent-project-name").value.trim();
      if (!name || preferences.agentProjects.some(key => key !== previous && projectFolder(key) === destination && projectName(key) === name)) {
        throw new Error(t("同じフォルダー内で区別できるプロジェクト名を入力してください。"));
      }
      if (destination !== projectFolder(previous)) {
        if (previous === projectFolder(previous) && preferences.agentProjects.includes(destination)) throw new Error(t("登録済みのフォルダーです。左のプロジェクト一覧から選んでください。"));
        if (!await confirmAction(t("作業フォルダーを変更しますか？") + "\n\n" + t("変更前: {path}", { path: projectFolder(previous) }) + "\n" + t("変更後: {path}", { path: destination })
          + "\n\n" + t("対話と設定を引き継ぎます。以後の読み取りと Changes の保存先は変更後のフォルダーです。"))) return;
        editingProject = await invoke("agent_change_project_folder", { projectPath: previous, destination });
        for (const id of agentSessionIDs) {
          const key = JSON.stringify([previous, id]);
          const newKey = JSON.stringify([editingProject, id]);
          for (const map of [agentPromptHistories, agentDrafts]) {
            if (map.has(key)) {
              map.set(newKey, map.get(key));
              map.delete(key);
            }
          }
        }
        if (agentProjectPath === previous) agentProjectPath = editingProject;
        preferences.agentProjects = [...new Set(preferences.agentProjects.map((path) => path === previous ? editingProject : path))];
        if (preferences.agentGitSelections?.[previous]) {
          preferences.agentGitSelections[editingProject] = preferences.agentGitSelections[previous];
          delete preferences.agentGitSelections[previous];
        }
        preferences.agentProjectNames[editingProject] = name;
        delete preferences.agentProjectNames[previous];
        preferences.lastAgentProject = editingProject;
        getElement("agent-project-root").value = projectFolder(editingProject);
        await savePreferences();
        await loadAgentProject(editingProject, session);
      }
      preferences.agentProjectNames[editingProject] = name;
      await savePreferences();
      renderAgentProjects();
      if (agentProjectPath === editingProject) {
        getElement("agent-project-path").textContent = name + (agentSessionID === null ? "" : " / " + sessionTitle(agentSessionID));
      }
      await invoke("agent_save_references", { projectPath: editingProject, folders: referenceDraft.map(({ alias, path }) => ({ alias: alias.trim(), path })) });
      await invoke("agent_save_git_repositories", { projectPath: editingProject, repositories: gitDraft.map(({ alias, path }) => ({ alias: alias.trim(), path })) });
      await loadProjectSettings();
      await refreshNativeGitMenu(editingProject);
      setLocalizedStatus(projectSettingsStatus, "プロジェクト設定を保存しました");
    });
  });

  // 削除対象の名前、日時、保存容量を最終確認に含める
  async function projectStorageDetails(sessionId = null) {
    const info = await invoke("agent_storage_info", { projectPath: editingProject, sessionId });
    const date = info.modified_ms === null ? t("記録なし") : new Date(info.modified_ms).toLocaleString(uiLocale());
    const size = info.bytes.toLocaleString(uiLocale()) + " bytes";
    const title = sessionId === null ? projectName(editingProject) : getElement("agent-project-session-select").selectedOptions[0]?.textContent;
    return [title, projectFolder(editingProject), t("更新: {date}", { date }), t("保存サイズ: {size}", { size }),
      info.sessions === null ? "" : t("対話数: {count}", { count: info.sessions })].filter(Boolean).join("\n");
  }

  function removeChatDrafts(project, onlySession = null) {
    for (const map of [agentDrafts, agentPromptHistories]) {
      for (const key of map.keys()) {
        const [path, session] = JSON.parse(key);
        if (path === project && (onlySession === null || onlySession === session)) map.delete(key);
      }
    }
  }

  function clearSelectedChat() {
    agentProjectPath = "";
    agentSessionID = null;
    agentSessionIDs = [];
    agentSessionTitles.clear();
    activateAgentSession("", null, []);
  }

  getElement("agent-project-delete-session").addEventListener("click", () => void projectAction(async () => {
    const id = Number(getElement("agent-project-session-select").value);
    if (!id || !await confirmAction(t("この対話を削除しますか？") + "\n\n" + await projectStorageDetails(id), "削除")) return;
    await invoke("agent_delete_session", { projectPath: editingProject, sessionId: id });
    if (agentProjectPath === editingProject) {
      const next = agentSessionID === id ? null : agentSessionID;
      if (agentSessionID === id) agentSessionID = null;
      await loadAgentProject(editingProject, next);
    }
    removeChatDrafts(editingProject, id);
    await loadProjectSettings();
    setLocalizedStatus(projectSettingsStatus, "対話を削除しました");
  }));

  for (const [action, question, button] of [
    ["archive", "このプロジェクトをアーカイブしますか？", "アーカイブ"],
    ["restore", "このプロジェクトを復元しますか？", "復元"],
    ["delete", "このプロジェクトを削除しますか？", "削除"],
  ]) {
    getElement("agent-project-" + action).addEventListener("click", () => void projectAction(async () => {
      const details = await projectStorageDetails();
      if (!await confirmAction(t(question) + "\n\n" + details + "\n\n" + t("作業フォルダー内のソースはそのまま残ります。"), button)) return;
      const project = editingProject;
      try {
        await invoke("agent_project_storage", { projectPath: project, action });
      } finally {
        await refreshArchivedProjects();
        if (archivedProjects.has(project) && agentProjectPath === project) clearSelectedChat();
      }
      if (action === "delete") {
        delete preferences.agentGitSelections?.[project];
        delete preferences.agentProjectNames[project];
        preferences.agentProjects = preferences.agentProjects.filter((path) => path !== project);
        if (agentProjectPath === project) clearSelectedChat();
        if (preferences.lastAgentProject === project) {
          preferences.lastAgentProject = "";
          preferences.lastAgentSession = null;
        }
        removeChatDrafts(project);
        await savePreferences();
      } else if (action === "restore") {
        await loadAgentProject(project, null);
      }
      renderAgentProjects();
      projectDialog.close();
    }));
  }

  // 中断は現在表示中の依頼に対応するIDにだけ届ける
  getElement("agent-stop").addEventListener("click", async () => {
    const requestID = agentRequestID;
    if (!requestID || agentStopping) return;
    agentStopping = true;
    updateAgentControls();
    setLocalizedStatus(agentStatus, "中断を処理しています…");
    try {
      const stopped = await invoke("agent_cancel", { requestId: requestID });
      if (agentRequestID === requestID && !stopped) {
        agentStopping = false;
        setLocalizedStatus(agentStatus, "まだ中断できません。応答待ちが続く場合はもう一度押してください");
      }
    } catch (error) {
      if (agentRequestID === requestID) {
        agentStopping = false;
        agentStatus.textContent = displayError(error);
      }
    } finally {
      updateAgentControls();
    }
  });

  // 入力履歴は対話ごとに持ち、古い対話も保存済みの依頼から復元する
  function promptHistory() {
    const key = JSON.stringify([agentProjectPath, agentSessionID]);
    if (!agentPromptHistories.has(key)) {
      agentPromptHistories.set(key, agentTurns.slice(-10).map((turn) => turn.prompt));
    }
    return agentPromptHistories.get(key);
  }

  function resetPromptHistoryNavigation() {
    promptHistoryOffset = 0;
    promptHistoryDraft = "";
  }

  agentPrompt.addEventListener("input", () => {
    resetPromptHistoryNavigation();
    updateAgentControls();
  });
  agentPrompt.addEventListener("keydown", (event) => {
    if (!agentProjectPath || event.isComposing || event.keyCode === 229
        || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey
        || !["ArrowUp", "ArrowDown"].includes(event.key)
        || agentPrompt.selectionStart !== agentPrompt.selectionEnd) return;
    const up = event.key === "ArrowUp";
    const history = promptHistory();
    if (!promptHistoryOffset) {
      // 複数行の下書きの途中では通常のカーソル移動を優先する
      if (!up || !history.length || agentPrompt.value.slice(0, agentPrompt.selectionStart).includes("\n")) return;
      promptHistoryDraft = agentPrompt.value;
    }
    event.preventDefault();
    promptHistoryOffset = Math.max(0, Math.min(history.length, promptHistoryOffset + (up ? 1 : -1)));
    agentPrompt.value = promptHistoryOffset ? history.at(-promptHistoryOffset) : promptHistoryDraft;
    const cursor = agentPrompt.value.length;
    agentPrompt.setSelectionRange(cursor, cursor);
    updateAgentControls();
  });

  getElement("agent-form").addEventListener("submit", event => {
    event.preventDefault();
    submitTurn();
  });

  // 生成前に停止した本文だけを通常の送信処理に戻す。下書きや添付は上書きしない
  getElement("agent-retry-context").addEventListener("click", event => {
    updateAgentControls();
    if (event.currentTarget.hidden || event.currentTarget.disabled) return;
    agentPrompt.value = agentTurns.at(-1).prompt;
    updateAgentControls();
    submitTurn();
  });

  async function submitTurn() {
    if (getElement("agent-send").disabled) return;
    const draft = agentPrompt.value;
    const prompt = draft.trim();
    const selection = agentSelection;
    const image = agentImage;
    const history = promptHistory();
    if (history.at(-1) !== prompt) history.push(prompt);
    if (history.length > 10) history.shift();
    agentBusy = true;
    agentPrompt.value = "";
    agentSelection = null;
    agentImage = null;
    resetPromptHistoryNavigation();
    agentRequestID = `mokuji-${Date.now()}-${++agentRequestSequence}`;
    updateAgentControls();
    setLocalizedStatus(agentStatus, "入力を計数中…");
    showInputBudget();
    const transcript = getElement("agent-transcript");
    const live = createAgentTurn(prompt, image?.name);
    transcript.append(live.article);
    showAgentTurnCount(1);
    scrollAgentTranscript(transcript);
    const started = performance.now();
    let waitMS = 0, pausedAt = null;
    const usage = getElement("agent-live-usage");
    let limits = null;
    let rounds = 0;
    let retry = 0;
    const renderUsage = () => {
      if (!limits) return;
      const elapsed = Math.max(0, Math.floor(((pausedAt ?? performance.now()) - started - waitMS) / 1000));
      const run = t("ツール往復 {rounds} · 経過 {elapsed}", { rounds: rounds + "/" + limits.tool_rounds,
        elapsed: elapsed + "s/" + limits.elapsed_seconds + "s" });
      const prefix = retry ? t("自動再試行 {count}/2", { count: retry }) + " · " : "";
      const seconds = generationStart === null ? 0 : Math.floor((performance.now() - generationStart) / 1000);
      const duration = seconds >= 300 ? t("今回の生成 {seconds}秒", { seconds }) + " · " : "";
      usage.textContent = duration + prefix + (latestModelRequest ? run + " · " + modelRequestLabel(latestModelRequest) : run);
    };
    let latestModelRequest = null;
    let generationStart = null;
    const timer = window.setInterval(renderUsage, 1000);
    const progress = new tauri.core.Channel();
    const requestId = agentRequestID;
    const submitted = documents.pendingDocuments();
    let refreshAutoSaves = Promise.resolve();
    progress.onmessage = ({ kind, text }) => {
      // Tauri はコールバックが戻ってから受信番号を進めるため、表示例外を通信へ伝えない
      try {
      const follow = transcript.scrollHeight - transcript.scrollTop - transcript.clientHeight < 32;
      switch (kind) {
        case "counting":
          setLocalizedStatus(agentStatus, "入力を計数中…");
          break;
        case "summarizing":
          setLocalizedStatus(agentStatus, "会話の履歴を要約中…");
          break;
        case "recovery":
          setLocalizedStatus(agentStatus, "履歴を要約して再計数中（入力 {tokens} / {limit} tokens、処理済み {done} / {total}）", text);
          break;
        case "approval_clock":
          waitMS = text.elapsed_ms;
          pausedAt = text.waiting ? performance.now() : null;
          renderUsage();
          break;
        case "run_limits":
          limits = text;
          renderUsage();
          break;
        case "tool_rounds":
          rounds = text;
          renderUsage();
          break;
        case "input_budget":
          showInputBudget(text.tokens, text.limit);
          break;
        case "model_request":
          generationStart = text.kind === "normal" ? performance.now() : null;
          latestModelRequest = text;
          modelRequests = [text, ...modelRequests.filter((record) => record.id !== text.id)].slice(0, 12);
          renderUsage();
          if (getElement("agent-context-dialog").open) void refreshModelRequests(false);
          break;
        case "replace_answer":
          live.answer.textContent = text;
          break;
        case "replace_thinking":
          live.thinking.textContent = text;
          live.details.hidden = !text;
          break;
        case "research": {
          const row = document.createElement("li");
          row.textContent = text;
          live.tools.append(row);
          break;
        }
        case "connection_retry":
          agentStatus.textContent = text;
          break;
        case "retry":
          retry = text;
          renderUsage();
          break;
        case "round":
          generationStart = performance.now();
          retry = 0;
          renderUsage();
          live.answer.textContent = "";
          setLocalizedStatus(agentStatus, "AIの応答を待っています…");
          break;
        case "thinking":
          live.details.hidden = false;
          live.thinking.append(text);
          setLocalizedStatus(agentStatus, "推論中…");
          break;
        case "answer":
          live.answer.append(text);
          setLocalizedStatus(agentStatus, "回答を受信中…");
          break;
        case "proposal_report":
          live.answer.textContent = text;
          setLocalizedStatus(agentStatus, "変更候補の作業結果");
          break;
        case "output_limit":
          appendOutputLimit(live, text);
          agentStatus.textContent = text;
          break;
        case "work_message":
          appendWorkMessage(live.tools, text);
          live.answer.textContent = "";
          break;
        case "tool":
          generationStart = null;
          retry = 0;
          renderUsage();
          appendToolRequest(live.tools, text.name, text.arguments);
          setLocalizedStatus(agentStatus, "ツール: {name}", { name: text.name });
          break;
        case "document_saved": {
          const doc = submitted.find(d => d.path === text.path);
          if (doc) documents.acceptSaved(doc, text.info);
          documents.renderAll();
          break;
        }
        case "save_approval":
          void approveSave(requestId, text).catch(console.error);
          break;
        case "git_worktree_check":
          replyToGitWorktreeCheck(requestId, text.check_id);
          break;
        case "auto_apply_check": {
          // 候補を受け取った時点の設定と未保存タブを返す。変更前の候補は処理しない
          const enabled = !agentStopping && getElement("agent-auto-apply").checked;
          void invoke("agent_auto_apply_ready", {
            requestId, proposalId: text.proposal_id,
            continueSaving: enabled && getElement("agent-continue-saving").checked,
            dirtyPaths: enabled ? documents.dirtyPaths() : null,
          }).catch(console.error);
          break;
        }
        case "auto_apply_result":
          if (text.error) {
            const failure = t("自動適用を完了できませんでした: {error}", { error: text.error });
            const line = document.createElement("div");
            line.textContent = failure;
            live.tools.append(line);
            setLocalizedStatus(getElement("agent-change-status"), "自動適用を完了できませんでした: {error}", { error: text.error });
          }
          refreshAutoSaves = refreshAutoSaves.then(async () => {
            if (text.directory && text.saved_paths.length) await documents.refreshDirectory();
            if (!text.directory) {
              for (const path of text.saved_paths) await documents.refreshSavedTab(path);
              if (text.saved_paths.length) documents.renderAll();
            }
          }).catch(console.error);
          break;
        case "git_target":
          renderGitTarget(text.repository);
          break;
        case "git_approval":
          showGitApproval(text);
          break;
        case "command_approval":
          if (requestId !== agentRequestID || agentStopping) break;
          toolApprovalID = text.approval_id;
          // 引数の境界と制御文字を見える形にし、モデル由来の文字列はテキストとして表示する
          getElement("agent-command-executable").textContent = text.executable;
          getElement("agent-command-cwd").textContent = text.cwd;
          getElement("agent-command-timeout").textContent = String(text.timeout_seconds);
          getElement("agent-command-argv").textContent = JSON.stringify(text.argv, null, 2)
            .replace(/[\u202a-\u202e\u2066-\u2069]/gi, c => "\\u" + c.charCodeAt(0).toString(16));
          setLocalizedStatus(agentStatus, "コマンド実行の確認を待っています…");
          if (!commandDialog.open) commandDialog.showModal();
          break;
        case "python_approval":
          toolApprovalID = text.approval_id;
          approveNextPython.checked = false;
          getElement("agent-python-cwd").textContent = text.cwd;
          getElement("agent-python-timeout").textContent = String(text.timeout_seconds);
          getElement("agent-python-code").textContent = text.code;
          setLocalizedStatus(agentStatus, "Python実行の確認を待っています…");
          if (!pythonDialog.open) pythonDialog.showModal();
          break;
      }
      if (agentStopping) setLocalizedStatus(agentStatus, "中断を処理しています…");
      if (follow && live.article.isConnected) scrollAgentTranscript(transcript);
      } catch (error) {
        console.error("MokujiCode progress display", kind, error);
      }
    };
    try {
      const turns = await invoke("agent_send", {
        projectPath: agentProjectPath,
        sessionId: agentSessionID,
        prompt,
        replyLanguage: preferences.replyLanguage,
        promptLanguage: uiLocale(),
        progress,
        requestId,
        selection,
        image,
        editorSnapshots: documents.snapshots(),
        autoPython: autoPython.checked,
      });
      await refreshAutoSaves;
      showAgentHistory(turns, live.details.open);
      setLocalizedStatus(agentStatus, turns.at(-1)?.error ? "依頼が停止しました" : "送信できます");
    } catch (error) {
      if (!live.answer.textContent && !live.thinking.textContent && !live.tools.childElementCount) live.article.remove();
      // 履歴保存前に送信処理そのものが失敗した場合は、空欄に限り元の入力を戻す
      if (!agentPrompt.value && !agentSelection && !agentImage) {
        agentPrompt.value = draft;
        agentSelection = selection;
        agentImage = image;
      }
      agentStatus.textContent = displayError(error);
    } finally {
      if (saveDialog.open) saveDialog.close();
      if (commandDialog.open) commandDialog.close();
      if (pythonDialog.open) pythonDialog.close();
      if (gitDialog.open) gitDialog.close();
      toolApprovalID = null;
      progress.onmessage = () => {};
      showAgentTurnCount();
      window.clearInterval(timer);
      usage.textContent = "";
      agentRequestID = null;
      autoPython.checked = false;
      agentStopping = false;
      agentBusy = false;
      updateAgentControls();
    }
  }
  renderAgentProjects();
  void refreshArchivedProjects().catch((error) => { agentStatus.textContent = displayError(error); });
  updateAgentControls();

  return { activate, receivePromptDrop, refreshLanguage };
}
