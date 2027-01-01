// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-11-29
// 見出し・Markdown描画・画像・リンク・HTML書き出しを扱う

import { t } from "./i18n.js";
import { preferences } from "./settings.js";
import { basename, getElement, invoke, save, setTranslatedMessage } from "./workspace.js";

/// HTML用テキストの特殊文字を変換し、Mokujiの目次リンクを安全に生成する
/// Markdownレンダラーへ渡す見出し名がHTML要素として解釈されることを防ぐ
export function escapeHTML(value) {
  return value.replace(/[&<>"']/g, (character) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[character] );
}

/// 開いている文書とプレビュー画面を結び付ける
export function createMarkdown({ activeTab, openPath, revealSourceHeading }) {
  const headingPanel = getElement("heading-panel");
  const previewContent = getElement("preview-content");
  const previewSurface = getElement("preview-surface");
  let markdownPreviewGeneration = 0;

  /// 見出し系列、HTML見出し、関数候補から現在本文の目次項目を抽出する
  /// コードフェンス内を候補から外し、各項目に元テキストの開始位置と深さを保持する
  function collectHeadings(text) {
    const result = [];
    let offset = 0;
    let fenced = false;
    const markers = preferences.headingFamily === "hash" ? ["######", "#####", "####", "###", "##", "#"]
      : preferences.headingFamily === "asterisk" ? ["****", "***", "**", "*"] : ["///", "//"];
    const customRules = parseCustomHeadingRules(preferences.customHeadingRules);
    for (const [index, line] of text.split(/\r\n|\r|\n/).entries()) {
      const trimmed = line.trimStart();
      if (/^(```|~~~)/.test(trimmed)) fenced = !fenced;
      if (!fenced) {
        let match                                          = null;
        for (const marker of markers) {
          if (trimmed.startsWith(`${marker} `) || trimmed === marker) {
            match = { title: trimmed.slice(marker.length).trim() || t("（見出し）"), level: marker.length === 3 && marker === "///" ? 1 : marker.length, };
            if (preferences.headingFamily === "comments") match.level = marker === "///" ? 1 : 2;
            break;
          }
        }
        if (!match) {
          for (const rule of customRules) {
            if (trimmed.startsWith(`${rule.marker} `) || trimmed === rule.marker) {
              match = { title: trimmed.slice(rule.marker.length).trim() || t("（見出し）"), level: rule.level };
              break;
            }
          }
        }
        if (!match && preferences.functionHeadings && /^(?:pub\s+fn|export\s+function|def|func|function|fn|procedure)\s+\w+/.test(trimmed)) {
          match = { title: trimmed, level: 2 };
        }
        const html = preferences.htmlHeadings ? trimmed.match(/^<h([1-6])\b[^>]*>(.*?)<\/h\1>/i) : null;
        if (html) match = { title: html[2].replace(/<[^>]*>/g, "").trim(), level: Number(html[1]) };
        if (match) result.push({ ...match, line: index + 1, offset });
      }
      offset += line.length + 1;
    }
    return result;
  }

  /// 本文から抽出した見出しを左ペインへ並べ、クリック位置へのジャンプを設定する
  /// プレビュー中はレンダリングHTMLの見出しへ、編集中はソース行へ移動する
  function renderHeadings(text) {
    headingPanel.replaceChildren();
    const headings = collectHeadings(text);
    if (headings.length === 0) {
      const empty = document.createElement("p");
      empty.className = "empty-hint";
      empty.textContent = t("見出しはここに表示されます");
      headingPanel.append(empty);
      return;
    }
    headings.forEach((heading, index) => {
      const button = document.createElement("button");
      button.className = "heading-item";
      button.style.paddingInlineStart = `${10 + Math.max(0, heading.level - 1) * 12}px`;
      button.textContent = heading.title;
      button.title = t("行 {line}: {title}", { line: heading.line, title: heading.title });
      button.addEventListener("click", () => {
        const tab = activeTab();
        if (tab?.preview) {
          const renderedHeadings = Array.from(previewContent.querySelectorAll("h1,h2,h3,h4,h5,h6"));
          const target = previewContent.querySelector(`#mokuji-heading-${index}`) ?? renderedHeadings.find((element) => element.textContent?.trim() === heading.title);
          target?.scrollIntoView({ block: "start", behavior: "smooth" });
        }
        else if (tab) {
          revealSourceHeading(heading);
        }
      });
      headingPanel.append(button);
    });
  }

  /// Markdownを安全なHTMLへ変換し、プレビュー内目次と見出しIDを追加する
  /// 本文のタグを文字として扱い、編集対象はレンダリング後も元のMarkdownとして保持する
  function renderMarkdown(tab) {
    const headings = collectHeadings(tab.text);
    const toc = headings.length ? `<nav class="rendered-toc"><strong>目次</strong><ul>${headings.map((heading, index) => `<li class="level-${heading.level}"><a href="#mokuji-heading-${index}">${escapeHTML(heading.title)}</a></li>`).join("")}</ul></nav>` : "";
    previewSurface.scrollTop = 0;
    try {
      const html = renderMarkdownSource(tab.text);
      previewContent.innerHTML = `${toc}${html}`;
      previewContent.querySelectorAll("h1,h2,h3,h4,h5,h6").forEach((heading, index) => heading.id = `mokuji-heading-${index}`);
      void resolveMarkdownImages(tab, previewContent, ++markdownPreviewGeneration);
    } catch (error) {
      previewContent.textContent = tab.text;
      setTranslatedMessage("本文をテキスト表示へ切り替えました: {error}", { error });
    }
    renderHeadings(tab.text);
  }

  /// 利用者が追加した見出しルールを記号と深さの配列へ変換する
  /// 入力欄の保存時にも同じ形式を検証し、長い記号から照合できる順序へ整える
  function parseCustomHeadingRules(source) {
    return source.split(/\r?\n/).flatMap((line) => {
      const match = line.trim().match(/^([^=\s]+)\s*=\s*([1-6])$/);
      return match ? [{ marker: match[1] , level: Number(match[2]) }] : [];
    }).sort((a, b) => b.marker.length - a.marker.length);
  }

  /// 目次行から選択中またはカスタムの見出し記号を取り除き、画面へ出す題名を返す
  /// HTML見出しのタグも外し、本文・目次・プレビューで見出し文字列を揃える
  function headingDisplayText(line) {
    const html = line.match(/^<h[1-6]\b[^>]*>(.*?)<\/h[1-6]>/i);
    if (html) return html[1] .replace(/<[^>]*>/g, "").trim();
    const selected = preferences.headingFamily === "hash" ? ["######", "#####", "####", "###", "##", "#"]
      : preferences.headingFamily === "asterisk" ? ["****", "***", "**", "*"] : ["///", "//"];
    const markers = [...selected, ...parseCustomHeadingRules(preferences.customHeadingRules).map((rule) => rule.marker)].sort((a, b) => b.length - a.length);
    const marker = markers.find((value) => line.startsWith(`${value} `) || line === value);
    return marker ? line.slice(marker.length).trim() : line.replace(/\s+#+\s*$/, "").trim();
  }

  /// Markdown表の行をセルへ分け、エスケープ済みパイプとコード中のパイプを維持する
  /// 外側の装飾用パイプは外し、セルの前後空白を整えて表描画へ渡す
  function parseMarkdownTableRow(source) {
    let text = source.trim();
    if (text.startsWith("|")) text = text.slice(1);
    if (text.endsWith("|") && !text.endsWith("\\|")) text = text.slice(0, -1);
    const cells = [];
    let cell = "";
    let escaped = false;
    let codeRun = 0;
    for (let index = 0; index < text.length; index += 1) {
      const character = text[index];
      if (escaped) { cell += character; escaped = false; continue; }
      if (character === "\\") { cell += character; escaped = true; continue; }
      if (character === "`") {
        let runLength = 1;
        while (text[index + runLength] === "`") runLength += 1;
        codeRun = codeRun === 0 ? runLength : codeRun === runLength ? 0 : codeRun;
        cell += "`".repeat(runLength);
        index += runLength - 1;
        continue;
      }
      if (character === "|" && codeRun === 0) {
        cells.push(cell.trim());
        cell = "";
      } else cell += character;
    }
    cells.push(cell.trim());
    return cells;
  }

  /// 表の区切り行から列ごとの左寄せ・中央・右寄せを判定する
  /// HTMLへ出す配置値は固定の三種類に絞り、任意文字列をstyle属性へ入れない
  function markdownTableAlignments(source) {
    if (!source.includes("|")) return null;
    const cells = parseMarkdownTableRow(source);
    if (!cells.length || !cells.every((cell) => /^:?-{3,}:?$/.test(cell))) return null;
    return cells.map((cell) => cell.endsWith(":") ? (cell.startsWith(":") ? "center" : "right") : "left");
  }

  /// 表の見出し・本文セルを配置指定付きHTMLへ変換する
  /// 各セルはインラインMarkdownとして描画し、行ごとの列数差は空セルで補う
  function renderMarkdownTable(headers, rows, alignments) {
    const headerHTML = headers.map((cell, index) => `<th style="text-align:${alignments[index]}">${renderInlineMarkdown(cell)}</th>`).join("");
    const rowHTML = rows.map((row) => `<tr>${headers.map((_cell, index) => `<td style="text-align:${alignments[index]}">${renderInlineMarkdown(row[index] ?? "")}</td>`).join("")}</tr>`).join("");
    return `<div class="table-wrap"><table><thead><tr>${headerHTML}</tr></thead><tbody>${rowHTML}</tbody></table></div>`;
  }

  /// Markdown本文を最小限のブロック・インライン構文へ変換し、安全な表示HTMLを返す
  /// 入力中のHTMLタグは文字としてエスケープし、リンク先は許可した方式だけを有効にする
  function renderMarkdownSource(source) {
    const lines = source.split(/\r\n|\r|\n/);
    const headingByLine = new Map(collectHeadings(source).map((heading) => [heading.line, heading]));
    const output           = [];
    let paragraph           = [];
    let listItems           = [];
    let orderedList = false;
    let codeLines                  = null;
    let headingIndex = 0;
    /// 段落に集めた連続行を一つのHTML段落として出力し、次のブロックに備える
    const flushParagraph = () => {
      if (paragraph.length) output.push(`<p>${renderInlineMarkdown(paragraph.join(" "))}</p>`);
      paragraph = [];
    };
    /// リスト項目を順序付きまたは順序なしリストとして出力し、次ブロックに備える
    const flushList = () => {
      if (listItems.length) output.push(`<${orderedList ? "ol" : "ul"}>${listItems.map((item) => `<li>${renderInlineMarkdown(item)}</li>`).join("")}</${orderedList ? "ol" : "ul"}>`);
      listItems = [];
    };
    /// 表を複数行まとめた後に次の未処理行へ移るため、走査添字を更新可能にする
    for (let index = 0; index < lines.length; index += 1) {
      const rawLine = lines[index];
      const line = rawLine.trimEnd();
      const trimmed = line.trim();
      if (codeLines) {
        if (/^(```|~~~)/.test(trimmed)) {
          output.push(`<pre><code>${escapeHTML(codeLines.join("\n"))}</code></pre>`);
          codeLines = null;
        } else codeLines.push(rawLine);
        continue;
      }
      if (/^(```|~~~)/.test(trimmed)) {
        flushParagraph(); flushList(); codeLines = [];
        continue;
      }
      if (!trimmed) { flushParagraph(); flushList(); continue; }
      const mokujiHeading = headingByLine.get(index + 1);
      if (mokujiHeading) {
        flushParagraph(); flushList();
        const htmlHeading = trimmed.match(/^<h([1-6])\b[^>]*>(.*?)<\/h\1>/i);
        const text = htmlHeading ? htmlHeading[2].replace(/<[^>]*>/g, "") : headingDisplayText(trimmed);
        output.push(`<h${mokujiHeading.level} id="mokuji-heading-${headingIndex++}">${renderInlineMarkdown(text)}</h${mokujiHeading.level}>`);
        continue;
      }
      const quote = trimmed.match(/^>\s?(.*)$/);
      if (quote) { flushParagraph(); flushList(); output.push(`<blockquote><p>${renderInlineMarkdown(quote[1])}</p></blockquote>`); continue; }
      if (/^(?:[-*_]\s*){3,}$/.test(trimmed)) { flushParagraph(); flushList(); output.push("<hr>"); continue; }
      const tableAlignments = index + 1 < lines.length ? markdownTableAlignments(lines[index + 1]) : null;
      if (tableAlignments && trimmed.includes("|")) {
        const headers = parseMarkdownTableRow(trimmed);
        if (headers.length === tableAlignments.length) {
          flushParagraph(); flushList();
          const rows = [];
          let rowIndex = index + 2;
          while (rowIndex < lines.length && lines[rowIndex].trim() && lines[rowIndex].includes("|")) {
            rows.push(parseMarkdownTableRow(lines[rowIndex]));
            rowIndex += 1;
          }
          output.push(renderMarkdownTable(headers, rows, tableAlignments));
          index = rowIndex - 1;
          continue;
        }
      }
      const listMatch = trimmed.match(/^([-+*])\s+(.*)$/);
      const numberedMatch = trimmed.match(/^\d+[.)]\s+(.*)$/);
      if (listMatch || numberedMatch) {
        flushParagraph();
        const nextOrdered = Boolean(numberedMatch);
        if (listItems.length && orderedList !== nextOrdered) flushList();
        orderedList = nextOrdered;
        listItems.push((listMatch?.[2] ?? numberedMatch?.[1]) );
        continue;
      }
      flushList();
      if (preferences.htmlHeadings && !mokujiHeading && /^<h[1-6]\b/i.test(trimmed)) {
        const htmlMatch = trimmed.match(/^<h([1-6])\b[^>]*>(.*?)<\/h\1>/i);
        if (htmlMatch) {
          flushParagraph();
          output.push(`<h${htmlMatch[1]} id="mokuji-heading-${headingIndex++}">${renderInlineMarkdown(htmlMatch[2].replace(/<[^>]*>/g, ""))}</h${htmlMatch[1]}>`);
          continue;
        }
      }
      paragraph.push(trimmed);
    }
    flushParagraph();
    flushList();
    if (codeLines) output.push(`<pre><code>${escapeHTML(codeLines.join("\n"))}</code></pre>`);
    return output.join("\n");
  }

  /// Markdownのインライン書式を安全なHTMLへ変換する
  /// 元テキストを先にエスケープし、リンクURLの方式を限定してHTML注入とスクリプトURLを避ける
  function renderInlineMarkdown(source) {
    let value = escapeHTML(source);
    const protectedFragments = [];
    /// HTMLにする断片を一時記号へ置き換え、装飾用正規表現から属性やコードを守る
    const protect = (html) => {
      const marker = `\uE000${protectedFragments.length}\uE001`;
      protectedFragments.push(html);
      return marker;
    };
    value = value.replace(/`([^`]+)`/g, (_match, code) => protect(`<code>${code}</code>`));
    value = value.replace(/!\[([^\]]*)\]\(([^)\s]+)(?:\s+["'][^"']*["'])?\)/g, (_match, alt, destination) => {
      const safeDestination = safeMarkdownLink(destination);
      if (!safeDestination) return alt;
      const sourceAttribute = /^https?:\/\//i.test(safeDestination)
        ? `src="${escapeHTML(safeDestination)}"`
        : `data-mokuji-image="${escapeHTML(safeDestination)}"`;
      return protect(`<img ${sourceAttribute} alt="${alt}" loading="lazy">`);
    });
    value = value.replace(/\*\*(.+?)\*\*/g, "<strong>$1</strong>").replace(/__(.+?)__/g, "<strong>$1</strong>");
    value = value.replace(/\*(.+?)\*/g, "<em>$1</em>").replace(/_(.+?)_/g, "<em>$1</em>");
    value = value.replace(/~~(.+?)~~/g, "<del>$1</del>");
    value = value.replace(/\[([^\]]+)\]\(([^)]+)\)/g, (_match, label, destination) => {
      const safeDestination = safeMarkdownLink(destination);
      if (!safeDestination) return label;
      const isExternal = /^(?:https?:|mailto:)/i.test(safeDestination) || safeDestination.startsWith("//");
      const linkClass = isExternal ? "url-link" : safeDestination.startsWith("#") ? "" : "local-link";
      const classAttribute = linkClass ? ` class="${linkClass}"` : "";
      return `<a${classAttribute} href="${escapeHTML(safeDestination)}">${label}</a>`;
    });
    value = value.replace(/\uE000(\d+)\uE001/g, (_match, index) => protectedFragments[Number(index)] ?? "");
    return value;
  }

  /// ローカル画像参照をMarkdownファイル基準で読み、プレビューまたはHTML本文へ設定する
  /// 画像は1枚10 MiB・埋め込み合計40 MiBまで扱い、世代番号で古いプレビュー更新を抑える
  async function resolveMarkdownImages(tab, root, generation = null) {
    const images = Array.from(root.querySelectorAll("img[data-mokuji-image]"));
    const cache = new Map();
    let embeddedBytes = 0;
    for (const image of images) {
      if (generation !== null && generation !== markdownPreviewGeneration) return;
      const reference = image.dataset.mokujiImage?.trim() ?? "";
      // AI回答に含まれる画像参照は、プレビューを開く操作だけでは取得しない
      if (tab.replyPreview) {
        replaceMarkdownImageWithPlaceholder(image);
        continue;
      }
      if (/^https?:\/\//i.test(reference)) {
        image.src = reference;
        image.removeAttribute("data-mokuji-image");
        continue;
      }
      let imagePath = reference.split(/[?#]/, 1)[0];
      try {
        if (/^file:/i.test(imagePath)) imagePath = new URL(imagePath).pathname;
        imagePath = decodeURIComponent(imagePath);
      } catch {
        replaceMarkdownImageWithPlaceholder(image);
        continue;
      }
      if (!imagePath || !tab.path) {
        replaceMarkdownImageWithPlaceholder(image);
        continue;
      }
      let data = cache.get(imagePath);
      if (!data) {
        try {
          data = await invoke("read_markdown_image", { documentPath: tab.path, imagePath });
          cache.set(imagePath, data);
        } catch {
          replaceMarkdownImageWithPlaceholder(image);
          continue;
        }
      }
      if (embeddedBytes + data.size > 40 * 1024 * 1024) {
        replaceMarkdownImageWithPlaceholder(image);
        continue;
      }
      embeddedBytes += data.size;
      image.src = data.dataUrl;
      image.removeAttribute("data-mokuji-image");
    }
  }

  /// 参照先を利用できない画像を、説明用の安全なテキスト表示へ置き換える
  /// Markdown由来のalt文字列はtextContentへ設定し、HTMLとして解釈させない
  function replaceMarkdownImageWithPlaceholder(image) {
    const placeholder = document.createElement("span");
    placeholder.className = "image-placeholder";
    placeholder.textContent = `画像: ${image.alt || image.dataset.mokujiImage || t("参照先を読み込めません")}`;
    image.replaceWith(placeholder);
  }

  /// MarkdownリンクのURLを検査し、WebViewが安全に扱える参照先だけを返す
  /// http・https・mailto・ページ内参照・相対パスを許可し、実行形式のスキームを除外する
  function safeMarkdownLink(destination) {
    const value = destination.trim().replaceAll("&amp;", "&");
    if (/^(https?:|mailto:|file:|#|\/|\.\/|\.\.\/)/i.test(value)) return value;
    if (!/^[a-z][a-z0-9+.-]*:/i.test(value)) return value;
    return null;
  }

  /// プレビュー内のリンクを種別ごとに開き、ローカル文書は既存のタブ管理へ渡す
  /// 同一ページ内アンカーはWebViewに残し、Web URL・メール・ファイル参照は対応するOS機能へ接続する
  async function handlePreviewLink(event) {
    if (event.defaultPrevented || event.button !== 0 || !(event.target instanceof Element)) return;
    const anchor = event.target.closest("a[href]");
    if (!anchor || !previewContent.contains(anchor)) return;
    const href = anchor.getAttribute("href")?.trim() ?? "";
    if (!href || href.startsWith("#") || href.startsWith("?")) return;
    event.preventDefault();
    if (/^(?:https?:|mailto:)/i.test(href) || href.startsWith("//")) {
      const destination = href.startsWith("//") ? `https:${href}` : anchor.href;
      try {
        await invoke("open_external_url", { url: destination });
      } catch (error) {
        setTranslatedMessage("外部リンクを開けません: {error}", { error });
      }
      return;
    }
    const tab = activeTab();
    if (!tab?.path) return setTranslatedMessage("ローカル文書リンクを開くには、編集中の文書を先に保存してください");
    try {
      const reference = href.split(/[?#]/, 1)[0];
      const destinationPath = /^file:/i.test(reference)
        ? localPathFromFileURL(reference, tab.path)
        : decodeURIComponent(reference);
      if (!destinationPath) return setTranslatedMessage("リンク先のファイル名を読み取れません");
      const path = await invoke("resolve_document_link", { documentPath: tab.path, destinationPath });
      await openPath(path);
    } catch (error) {
      setTranslatedMessage("リンク先を開けません: {error}", { error });
    }
  }

  /// file URLを利用中OSの絶対パスへ変換し、ローカル文書を開くRustコマンドへ渡す
  /// パーセントエンコードを戻し、Windowsドライブ文字とネットワーク共有も区別する
  function localPathFromFileURL(value, sourcePath) {
    const url = new URL(value);
    let pathname = decodeURIComponent(url.pathname);
    const host = url.hostname && url.hostname !== "localhost" ? url.hostname : "";
    if (/^[A-Za-z]:[\\/]/.test(sourcePath)) {
      if (host) return `\\\\${host}${pathname.replaceAll("/", "\\")}`;
      return pathname.replace(/^\/([A-Za-z]:\/)/, "$1").replaceAll("/", "\\");
    }
    return host ? `//${host}${pathname}` : pathname;
  }

  /// Markdown本文を目次付きの単一HTMLへ変換し、保存先をネイティブダイアログから指定する
  /// HTMLはサニタイズ済みレンダリング結果を使い、元ファイルへの上書きを保存前に防ぐ
  async function exportHTML() {
    const tab = activeTab();
    if (!tab) return;
    const destination = await save({ title: t("MarkdownをHTMLとして書き出す"), defaultPath: `${tab.path ? basename(tab.path).replace(/\.[^.]+$/, "") : "Untitled"}.html` });
    if (!destination) return;
    if (tab.path) {
      try {
        if (await invoke("same_file_path", { sourcePath: tab.path, destinationPath: destination })) {
          return setTranslatedMessage("編集中のMarkdownとは別のファイルをHTMLの保存先に選んでください");
        }
      } catch (error) { return setTranslatedMessage("保存先を比較できません: {error}", { error }); }
    }
    const body = renderMarkdownSource(tab.text);
    const renderedContent = document.createElement("div");
    renderedContent.innerHTML = body;
    await resolveMarkdownImages(tab, renderedContent);
    const headingList = collectHeadings(tab.text).map((heading, index) => `<li class="level-${heading.level}"><a href="#mokuji-heading-${index}">${escapeHTML(heading.title)}</a></li>`).join("");
    const withIds = renderedContent.innerHTML;
    const html = `<!doctype html><html lang="ja"><meta charset="UTF-8"><title>${escapeHTML(tab.path ? basename(tab.path) : "MokujiCode")}</title><style>body{max-width:900px;margin:2em auto;padding:0 1em;font:16px/1.75 system-ui,sans-serif}a{color:#1671c7}a.local-link{color:#187a3d}a.url-link{color:#b45309}pre{overflow:auto;background:#f4f6f8;padding:1em}.table-wrap{overflow-x:auto}table{border-collapse:collapse;margin:1em 0;min-width:50%}th,td{border:1px solid #8886;padding:6px 12px}th{background:#8882}img{max-width:100%;height:auto}.image-placeholder{color:#687386}.rendered-toc{border:1px solid #ccd3dc;padding:1em}li.level-2{margin-left:1em}li.level-3,li.level-4{margin-left:2em}</style><nav class="rendered-toc"><strong>目次</strong><ul>${headingList}</ul></nav><main>${withIds}</main></html>`;
    try {
      await invoke("write_text_file", { path: destination, content: html });
      setTranslatedMessage("HTMLを書き出しました");
    } catch (error) { setTranslatedMessage("HTMLを書き出せません: {error}", { error }); }
  }

  return { collectHeadings, renderHeadings, renderMarkdown, handlePreviewLink, exportHTML };
}
