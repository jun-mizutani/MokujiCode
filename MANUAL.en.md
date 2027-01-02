# MokujiCode Manual

**One Send button**　Enter a new request or describe the remaining work in the same chat. The model selects a prior task when the request clearly continues it. The app verifies the selected history entry and supplies saved work records. Ambiguous requests proceed as ordinary messages. Review pending changes in Changes before continuing.

[English README](README.en.md) · [日本語マニュアル](MANUAL.md)

Use MokujiCode to inspect a project with a local model, review and save its proposed changes, and use build or test results to plan the next revision. This guide uses the labels shown in the English interface.

| I want to… | Start here |
| --- | --- |
| Send my first prompt | [Set up a project and model](#1-set-up-a-project-and-model) |
| Read a reply or apply a diff | [Review and save changes](#review-and-save-changes) |
| Build, run, or test saved files | [Use build, run, and test results for the next revision](#use-build-run-and-test-results-for-the-next-revision) |
| Inspect summaries and recover a stopped request | [Manage context in long chats](#manage-context-in-long-chats) |
| Find the app's files or fix a problem | [Data locations](#data-locations) · [Troubleshooting](#troubleshooting) |

See the [English README](README.en.md) for instructions on building MokujiCode from source.

## What MokujiCode does and how its workspaces fit together

| Page | Main tasks | Sidebar |
| --- | --- | --- |
| **AI Chat** | Talk to the model, inspect Changes, and run development steps | Projects and chats, limits, development steps, and LLM Server |
| **Edit** | Edit source and Markdown, and inspect files after applying changes | Heading outline and files |
| **Markdown Preview** | Read rendered headings, tables, code, and images | Heading outline and files |

MokujiCode opens in **AI Chat**. It restores the previous project and chat when a saved selection is available. Use the buttons at the top or the OS **View** menu. The shortcuts are `⌘1`–`⌘3` on macOS or `Ctrl+1`–`Ctrl+3` on Windows and Linux. Drag the divider to resize a pane, or focus it and use the left and right arrows. AI Chat and the editor remember their widths separately.

A request continues while you view the editor or preview. Returning to AI Chat restores the selected project and chat. The interface uses green when ready to send and a red tone while a response is in progress.

## 1. Set up a project and model

### Choose a project and chat

1. Open **AI Chat**.
2. Choose **＋ Project** and select a working folder. Use the repository root for existing code or a dedicated folder for a prototype.
3. Select the project's first chat. The first request becomes its title. Use **＋ Chat** for a separate task or investigation.
4. Select a chat in the sidebar to return to its transcript, proposals, and context.

The app restores the project and chat selection at the next launch. While the app is open, each chat retains its draft and attached code when you switch sessions. The turn count represents user requests. Tool rounds within a request are counted separately.

### Register a server and GGUF model

Open **LLM Server → Server Settings…** in the sidebar or **AI → Server Settings…** in the OS menu. You can save up to eight profiles.

| Setting | What to enter |
| --- | --- |
| Profile slot and name | A name you can recognize in the sidebar |
| Working directory | The server's working directory and base for relative paths |
| llama-server | The server executable |
| Model (GGUF) | The model file |
| Protocol | HTTP on a local or trusted LAN connection, or HTTPS through a TLS-enabled proxy |
| Host and port | A local address such as `127.0.0.1`, or the remote computer's hostname/IP address and listening port |
| Model alias | The alias for an app-managed launch, or a model name accepted by the external server |
| Context length and parallel slots | Context choices are 32, 64, 128, 256, 512, and 1,024 Ki tokens. One Ki is 1,024 tokens. The default is 128 Ki (131,072 tokens). Saved custom values are also selectable. |
| Output tokens per reply | The output requested for one generation. The default is 24,576 tokens. |
| temperature, top-k, top-p, min-p | Sampling options for an app-managed server |
| K and V cache types | KV cache representation for an app-managed server |
| Thinking budget | Enable it to add `--reasoning-budget` to the launch arguments |
| Jinja and extra arguments | Template handling and additional options, with one argument per line |
| Multimodal and vision projector | Projector options for an app-managed server. Turning Multimodal off preserves the path. |
| Image generation model (ComfyUI) | Stores the model name in the profile. In-app image generation is unavailable. |
| Start the server at app launch | Starts an HTTP loopback profile at app startup. Disabled for remote hosts and HTTPS endpoints. |

### Choosing output and Thinking limits

New profiles request up to 24,576 tokens per generation. Existing profiles keep their saved values. To use these settings, select the profile in Server Settings, set the output limit to 24,576 and save. The optional Thinking budget starts at 8,192 and is off by default. Enable it and restart the managed server to pass `--reasoning-budget 8192` in standard launch mode. For a custom command or an external server, configure the server command directly.

With one 128 Ki slot, normal input can use 106,240 tokens. If Thinking uses 8,192 tokens, about 16,384 remain for the answer and tool calls. For a 32 Ki slot the effective output limit is 8,192, so choose a smaller Thinking budget. The server and model determine how the budget is enforced.

Search stops at the first limit reached, including 1,000 matching lines, roughly 64 KiB of result entries, 5,000 entries scanned or two seconds. Long paths and excerpts reduce the number of results. Narrow the path or query when `truncated` is true.

Use the browse buttons to choose the working directory and files. For an HTTP loopback endpoint, **Preview Launch Arguments** shows the working directory and argument array. An external host or HTTPS endpoint is marked as connection-only; MokujiCode disables app-managed launch and auto-start for it. Choose **Save to This Slot** to save and select the profile. While a managed server is running, saved launch settings take effect the next time it starts. A chat or summary uses the connection settings active when the operation starts. If the save button is disabled while work is in progress, wait for it to finish.

**Multimodal** is a server launch option. The Markdown preview can display images referenced in a document.

### Start the server and check the connection

Choose **Start** to launch the selected profile, then wait for **Loading Model…** to change to **Running**. **Logs** shows the last 16 KiB of the managed server's output. To launch another profile, choose **Stop**, switch models, and start it again.

### Connect to a server on another computer

Run the server on the other computer and register its endpoint in MokujiCode.

1. Start `llama-server` on the server computer and bind it to an interface reachable by the client. A LAN example is `--host 0.0.0.0 --port 8080`. When possible, bind to that computer's LAN address instead of every interface.
2. Configure its firewall to accept connections only from the intended LAN or VPN. Avoid exposing the server directly to the public internet. Use a VPN or an HTTPS-enabled reverse proxy for connections across untrusted networks.
3. In **Server Settings…**, select **Protocol**, then enter the server computer's hostname or IP address and port. Match the model alias, context length, and number of parallel slots to the running server.
4. Save and select the profile, then send a request from AI Chat. Manage the remote process and logs on the server computer.

For example, if the server computer's LAN address is `192.168.1.40`, start it there with:

```sh
./llama-server -m /path/to/model.gguf -c 131072 -np 1 --host 0.0.0.0 --port 8080 --alias remote-model
```

In MokujiCode, select **HTTP** and enter `192.168.1.40`, port `8080`, alias `remote-model`, context length **128 Ki**, and **1** parallel slot. `0.0.0.0` is the server-side bind address; enter the server computer's LAN address in MokujiCode.

For a remote profile, the sidebar continues to show **Stopped (external servers can still be used)**. This status tracks processes launched by MokujiCode; the app checks the remote service when a request is sent. Use plain HTTP only on a trusted LAN or VPN. MokujiCode does not currently send an API key, so it cannot connect directly to a server that requires API-key authentication.

AI Chat counts input using `POST /v1/chat/completions/input_tokens`. Tool use also depends on the model and chat template. See the [llama-server documentation](https://github.com/ggml-org/llama.cpp/tree/master/tools/server).

## 2. Send a prompt, read the reply, and apply changes

Drop a PNG into the prompt field or choose **Attach PNG…**. Check the thumbnail, write your request, and send it. Each request accepts one PNG up to **5 MiB (5,242,880 bytes) and 16,777,216 pixels**. The original PNG bytes go to the server, and the chat records the filename. To show the same image in a later request, attach it again. Choose a model that accepts images. For a managed llama-server, enable **Multimodal**, configure the matching `mmproj`, and restart the server.

Dropping other file types into the prompt field inserts their absolute paths at the cursor, one per line. To ask the model to read a file, use one in the working project or a registered reference folder.

For a first request, ask the model to inspect the project and summarize the README. For implementation, include the file, expected behavior, and how to verify it. For example:

```text
Inspect how src/parser.rs handles empty input.
Return an error that explains the problem for an empty string.
Check the existing tests and related code.
Submit the edit as a proposal in Changes.
```

The model gets the tool definitions and requests actions with arguments. Rust validates the paths and arguments and returns file listings, search hits, content, or proposal IDs. The model uses that information to respond or choose another operation.

| Status | What is happening |
| --- | --- |
| **Counting Input Tokens…** | The server counts instructions, history, the prompt, and any tool definitions or results in the input. |
| **Waiting for the Model…** | The app has requested a generation from `llama-server`. |
| **Thinking** | Streamed reasoning appears above the reply. You can collapse it. |
| Tool activity | The interface shows the requested tool. |
| **Receiving Reply…** | The reply body is streaming into the conversation. |
| Tool rounds and elapsed time | This request's tool rounds and elapsed time, separate from the chat's total turn count. |

Choose **Cancel** to stop the active request. The chat can retain the text already received, the stop reason, and excerpts from tool results.

### Recall a sent prompt

When the field contains a prompt and the app can send it, **Send** is blue. Sending clears the field and disables the button. You can draft a new request while waiting.

On the first line of the prompt field, press **↑** to recall up to ten requests from the same chat, starting with the most recent. Press **↓** to move toward newer requests and then back to the preexisting draft. Edit the recalled text before sending it.

### Change the AI Chat text size

Use the minus, zoom percentage, and plus controls to adjust the transcript and prompt field. Select the zoom percentage to return to 100%. The keyboard shortcuts are `⌘+`, `⌘−`, and `⌘0` on macOS, or the corresponding Ctrl combinations elsewhere. AI Chat saves its zoom independently of the other pages.

### Attach selected code or read unsaved text

1. Select a project in **AI Chat**.
2. Open a project file in **Edit** and select the lines to discuss.
3. Choose **Attach Selected Code**. AI Chat shows the attachment with the relative path and line range. Expand it to review its contents.
4. Write the prompt and send it. Remove the attachment if you choose to send only the prompt.

The attachment is a snapshot of the selection, up to 8 KiB, and can include unsaved text. For a model read, saved disk content is the default. Ask it to use the current editor version if needed. The model can pass `source: "editor"` to `read_file`. Save the document before fetching the disk revision for a line replacement proposal.

### Inspect large files and projects

Use a focused request such as “Search under `src/` for the function name and read its definition and main callers.” Narrow a broad search or split a read by line ranges when a result shows `truncated`.

| Tool | The status shows the tool name. The transcript lists requested tools and arguments in order, with excerpts for long values. |
| --- | --- |
| `list_files` | List entries in the chosen folder |
| `search_files` | Search for text or a regular expression. Up to 1,000 matching lines and roughly 64 KiB of results, with a 2 MiB per-file limit and a 32 MiB scan limit. |
| `file_info` | Get the total line count, byte count, and revision of a UTF-8 file |
| `read_file` | Read up to 64 KiB of text per call. Specify a line range for a larger file. Range reads can scan up to 32 MiB. |
| `run_python` (when an OS sandbox is available) | Run Python 3 in isolation after approval. Code is limited to 32 KiB; timeout is 1–600 seconds. |

The editor's whole-document size limit is separate from the limit on text returned to the model by one call.

### Review and save changes

When creating a file through Changes, each participant has a distinct role.

| Who | What they do |
| --- | --- |
| You | Request the file, give its destination and expected behavior, then review the proposal in Changes and choose to apply and save it. |
| Model | Reads the request and research results, then asks to call `propose_file` with the destination and contents. |
| App | Validates the tool request and shows the proposal in Changes. After you choose to apply and save it, the app checks the target and writes the file to disk. |

A reply saying “I will create this file” describes the model's plan. Use Changes to see whether a proposal exists and whether it has been applied. When resuming work on several files, you can mention which file you saved and name the file to create next.

**Deliverables** at the end of the chat shows which files need proposals, await review, or have been applied. If you apply the HTML and its referenced JavaScript file is still missing, the JavaScript file remains listed as needing a proposal. Send a follow-up request to have the app pass the remaining target to the model.

#### Open a reply or ask for a proposal

**Open Reply** opens the latest answer in the current chat in a **Reply Preview** tab, with Markdown headings and code blocks rendered. You can close this tab after reading it or use **Save** to keep a copy.

To use code from the reply, copy it into an existing editor tab or a new document, then save. To have the model prepare a project change, give it the relative path and ask for a proposal in **Changes**. The model's proposal tool creates a diff you can review.

**Changes** shows the pending proposal count and has an orange background while unseen pending proposals are available. Opening it selects the newest pending proposal. The list shows pending proposals first, followed by applied proposals. Select a row to see its diff. When all proposals have been applied, the newest applied proposal is selected. For a batch, switch among the target files to review their before-and-after text. To inspect more of a file, open it in the editor.

A proposal is saved in **Changes** for review. The target file changes when you apply the proposal.

**Review and save a change to one file** · [PlantUML source](diagrams/changes-single-file.en.puml)

![Review and save a change to one file](diagrams/changes-single-file.en.svg)

#### Edit an existing file

1. Open **Changes** and select the proposal by path and ID.
2. Read the before-and-after text and check that it covers the requested behavior and any necessary related changes.
3. Choose **Apply and Save**, or the equivalent action for the entire batch. Rust checks the current source revision and writes the files to disk.
4. Inspect the saved text in the editor. If the file is already open in a clean editor tab, it is reloaded.
5. Reopen the saved proposal in **Changes** if you want to revisit the diff.

**Apply and Save** writes to disk after checking the saved version. Unsaved edits stop this operation. **Apply** on a single existing-file proposal updates the editor tab only. For two separate proposals, apply the first, return to Changes and apply the second, then review the combined text and choose **File → Save** before testing. If an earlier change shifted the lines, the original text must still match uniquely. Check for external updates or overlapping edits before requesting a new proposal.

In **Changes**, toggle **Automatically Apply and Save New Proposals** to let the app verify and save future proposals. You can switch it while waiting for the model. The setting takes effect with the next proposal, and existing pending proposals remain available for manual review. It starts off when you launch the app. Unsaved edits and conflicting external updates stop the save.

**A proposal can stay pending even with automatic saving on.** The model can indicate the purpose of a change in its tool arguments. The app waits for manual review when this information is missing, or when the model indicates proposal-only or staged work. Check the target and diff in Changes, then apply and save the proposals you want.

To save several changes in one turn, also select **Continue after saving (experimental, up to 4 proposals)** in Changes. It starts off. For example, when you request a carousel and an entrance, the app sends the carousel save result to the model. The model can then read the revised file and propose the entrance. The app stops after four saved proposals. A batch covering multiple files counts as one proposal.

**When research takes time** During implementation, the app prompts the model to propose a small change after four read-only rounds. After eight such rounds or 300 seconds from the start or latest save, whichever comes first, it narrows the available tools. After two further research rounds it asks for a partial report. Reading four files in one response counts as one round. The app waits for the current generation to finish before changing direction. Each save resets the research count. Questions and reviews retain normal exploration. After a partial report, check Changes and request the remaining work in the same chat.

Turn off **Automatically Apply and Save New Proposals** to review the next proposal manually. Earlier saves remain in place. Review each result in Changes and verify the behavior by building or running the project.

**Recorded Proposal Results** appears at the start of the answer. The app builds it from proposal IDs, paths, save states, diff excerpts, and commands recorded for the turn. The model is asked to include evidence, decisions, outstanding checks and the next step in its regular reply. The app attaches an excerpt of the latest public work note when available. Use the recorded results to verify what was saved or tested.

When the model returns text with tool requests, the app saves it as a **Work Message**. It appears once, immediately before the first tool request from that model response, and remains separate from the final answer when you reopen the chat.

**Apply a proposal while protecting unsaved edits** · [PlantUML source](diagrams/changes-editor-buffer.en.puml)

![Apply a proposal while protecting unsaved edits](diagrams/changes-editor-buffer.en.svg)

#### Apply related edits as a batch

Use `propose_edit` for a unique inline replacement. Ask for one `propose_edits` proposal when you need several replacements in one file or across multiple files. A batch can also create files. Each replacement's old text must match a unique location in the original file.

A batch has one proposal ID. Edits to the same file appear as one file entry. For multiple files, select each file in **Changes** to review it. **Apply and Save** checks all targets first, then saves each file atomically. If a later write fails, earlier saves remain on disk. The app reports those paths and keeps the proposal pending for review.

**Group edits to one or several files in one proposal** · [PlantUML source](diagrams/changes-grouped-files.en.puml)

![Group edits to one or several files in one proposal](diagrams/changes-grouped-files.en.svg)

For separate proposals to the same file, use **Apply and Save** one at a time or **Save Pending Changes in Order** to apply them from oldest to newest. When the current version matches a change saved in this chat and each original text span still matches uniquely, the app updates only those spans. Open editor tabs with saved contents reload after each save. Conflicting or ambiguous edits, unsaved editor changes, and external file changes stop the save. Earlier saves stay on disk, and the failed and subsequent proposals remain pending.

For a line-based edit on a changed version, the app requires a version produced by a previous application in this chat. The original text must be unique in both versions and still cover entire lines. If the original lines were duplicated or you edited the file manually, request a fresh proposal against the current text.

**Save separate proposals in order** · [PlantUML source](diagrams/changes-separate-proposals.en.puml)

![Save separate proposals in order](diagrams/changes-separate-proposals.en.svg)

Each proposal can operate on a file up to 256 KiB. The old and new text of one replacement can each be up to 64 KiB. A batch can contain up to 16 replacements and file creations combined, and the JSON arguments for one edit request can use up to 256 KiB in UTF-8. For a long implementation, save a skeleton first, then review additions or edits one function or range at a time so each generation fits its output budget.

#### Create a file or folder

Ask for a new file at a project-relative path, such as `examples/hello.c`. Open **Changes**, review the destination and contents, and choose **Apply and Save**. If the path is already in use, ask for a new name or have the model read the file and propose an edit.

If a parent folder is missing, the model can use `create_directory` to propose creating it. Approve **Create Folder** in **Changes**, then ask it to continue using the original file path. For several missing levels, create the outer folder first.

#### Delete an unwanted proposal

Select the unapplied proposal in **Changes** and choose **Delete Proposal…**. Confirm the proposal ID and path. This removes that proposal from the chat. A proposal that failed to apply and is still pending can also be removed.

## 3. Use the editor and Markdown preview

The table lists the initial shortcuts. The **Key Bindings** field in **Settings** lets you change search and macro shortcuts.

| Action | macOS | Windows / Linux | Notes |
| --- | --- | --- | --- |
| New document | ⌘N | Ctrl+N | **File → New** |
| Open a file | ⌘O | Ctrl+O | **File → Open…** |
| Save | ⌘S | Use the File menu | Ctrl+S finds the next match by default |
| Save As | ⌘⇧S | Use the File menu | **File → Save As…** |
| Switch to AI Chat, Edit, or Markdown Preview | ⌘1 / ⌘2 / ⌘3 | Ctrl+1 / Ctrl+2 / Ctrl+3 | Also available in the **View** menu |
| Zoom in | ⌘+ | Ctrl+Plus | Applies to the current workspace |
| Zoom out | ⌘− | Ctrl+Minus | |
| Reset zoom to 100% | ⌘0 | Ctrl+0 | |
| Undo | ⌘Z | Ctrl+Z | |
| Redo | ⌘⇧Z | Ctrl+Shift+Z | |
| Copy | ⌘C | Ctrl+C | |
| Cut | ⌘X | Ctrl+X | |
| Paste | ⌘V | Ctrl+V | |
| Select all | ⌘A | Ctrl+A | |
| Open search | Ctrl+F | Ctrl+F | Set `showSearch=cmd+f` to use Command on macOS |
| Find next | Ctrl+S | Ctrl+S | |
| Find previous | Ctrl+R | Ctrl+R | |
| Use the selection as the search term | Ctrl+L | Ctrl+L | |
| Start or stop macro recording | Ctrl+Shift+M | Ctrl+Shift+M | |
| Replay a macro | Ctrl+P | Ctrl+P | |
| Export HTML | ⌘⇧H | Ctrl+Shift+H | |
| Close the tab | ⌘W | Ctrl+W | |
| Create an editor tab | ⌘T | — | |
| Switch to the previous or next tab | ⌘[ / ⌘] | — | |

In **Key Bindings**, enter one `action=shortcut` assignment per line. Separate alternative keys for the same action with commas, as in `showSearch=ctrl+f, cmd+f`. Standard editing shortcuts also use the OS and WebView behavior.

### Open and save files

Use the OS **File** menu for **New**, **Open…**, **Save**, and **Save As…**. Choosing one from AI Chat switches to the editor. You can also drop a file into the editor or select it from the file list. Open files use separate tabs. A dot marks unsaved edits.

The editor can open up to 64 MiB and save up to 128 MiB of UTF-8 text. Choose a destination when first saving a document, or use **Save As…** for another path. Use **Check for Disk Changes** to inspect external changes detected by file size, modification time, and SHA-256.

Before a normal save, the app compares the on-disk revision with the revision last opened or saved. If the disk file changed or was deleted, the app stops and retains your editor text. Use **Save As…** to keep a separate copy, or inspect the disk version with **Check for Disk Changes**. A successful save prepares a temporary file and then replaces the destination.

### Navigate headings and files

The **Headings** sidebar jumps within the open document. Under **Settings**, choose heading rules for Markdown markers, comments, HTML headings, function candidates, or custom patterns. You can also control comment display, line numbers, and the ruler.

Use the file sidebar to move to a parent directory, choose a folder, refresh, jump to a location, or sort by name, date, or size. The sidebar's browsing directory is independent of the working project in AI Chat. Check the chosen project before asking the model to inspect a file.

### Preview Markdown and export HTML

Switch to **Markdown Preview** to render headings, lists, tables, code, and images. Relative images and document links are resolved against the saved Markdown file's location. Save the source at its intended project path before checking relative assets.

Export HTML with `⌘⇧H` or `Ctrl+Shift+H`. Local relative images can be embedded up to 10 MiB per image and 40 MiB in total. Open exported HTML to verify links and images before sharing it.

### Search, replace, and replay a macro

Press `Ctrl+F` to open search in the editor or preview with the initial settings. In **Edit**, open the replacement field to replace one match or all matches. For project-wide search, use the AI Chat search tool or an external search tool.

Choose **Record Macro**, perform the edits, stop recording, and replay them. A macro can include up to 10,000 operations such as typing, deletion, cursor movement, and navigation. Review key assignments in **Settings**.

## 4. Settings and project management

### Choose the display and reply languages

In **Settings** on the editor page, set **Display Language** and **Model Reply Language** separately. For display, choose **Follow System**, **日本語**, or **English**. **Follow System** uses the WebView's preferred languages, with Japanese as the fallback. **View → Display Language** also changes the display language immediately and saves it for the next launch.

The display setting applies to the editor, chat, status messages, app-provided OS menus, and confirmation dialogs. The operating system controls the labels in native file pickers and system-provided menu entries.

For model replies, choose **Match the Prompt**, Japanese, or English. The next request uses the selected language without a server restart. Saved replies, source files, and logs retain their original text.

### Edit system prompts

Open **AI → System Prompts…**. Select the purpose and Japanese or English, edit the text, and choose **Save**. **Restore Default** resets the selected purpose and language. Switching tabs or languages within the open dialog retains the current draft for each selection.

| Purpose | When it is used |
| --- | --- |
| **Conversation** | Answering requests, inspecting code, and using tools |
| **Context Compaction** | Automatic compaction and **Compact Now…** |
| **Rebuild Summary** | Generating a new summary from the original transcript through a chosen boundary |
| **Independent Review** | Evaluating a document or a code selection in a separate request |

The display language selects which prompt version is sent to the model. For example, to use an English UI and receive Japanese replies, edit the English regular-chat prompt and choose Japanese under **Model Reply Language**. Prompts are shared across projects and models. Changes apply to the next matching request. Rebuild a saved summary to use updated summary instructions.

### Data locations

| Data | Location |
| --- | --- |
| Sources, Markdown, and applied changes | The opened or selected path, or the project path reviewed in **Changes** |
| Requests, replies, stop records, proposals, and summary versions | `agent/` under the app data directory |
| System prompts by language and purpose | `system-prompts.json` |
| Up to eight server profiles and the active slot | `server-profiles.json` |
| Project run limits and development steps | `*.limits.json` and `*.development.json` in `agent/` |
| Display and reply languages, zoom, panel widths, favorites, startup folder and key bindings | `preferences.json` |
| Registered folders, project identifiers and names, last project and chat number, Git selections | `projects.json` |
| Startup language for native menus | `ui-language` |

| OS | Typical app data directory |
| --- | --- |
| macOS | `~/Library/Application Support/org.mztn.MokujiCode/` |
| Windows | `%APPDATA%\org.mztn.MokujiCode` |
| Linux | `${XDG_DATA_HOME:-$HOME/.local/share}/org.mztn.MokujiCode/` |

On the first launch after MokujiTauri, the app carries the old application data into this location. If the same item exists in both locations, the new copy takes priority and the older conflicting item remains in the old folder.
#### Import previous settings

Launch the update once under the same OS account. For missing settings files, the app reads `mokuji-code-preferences` from the same WebView’s localStorage, falling back to `mokuji-tauri-preferences` if the first key is absent. Existing JSON files take priority. The original entries remain available for recovery. Subsequent changes are saved by Rust.

If loading fails, the app suspends saving preferences and the project list for that run to protect existing data. Check permissions and JSON contents, restore a backup if necessary, and restart.

#### Back up history or move a working folder

Select the project in the sidebar, open **Project Settings…**, edit **Project name**, and choose **Save**. The folder name and chat history stay intact.

To separate implementation and review, choose the same folder again with **＋ Project** and confirm. The app registers a numbered project and opens its settings. Edit the name and save. Chats and project settings are independent. Both projects share files and the Git working tree, so edits saved in either are visible in both.

The first registration uses the normalized path for storage. Additional registrations use a unique identifier together with the path. If you move that folder, use **Project Settings…** on the existing project to link its chats and settings to the new location. The mapping is stored in `agent/project-folders.json`.

- The first chat stores individual turns such as `0.json` and `1.json` in `agent/<project ID>.turns/`.
- Additional chats use `agent/<project ID>.sessions/<chat number>.turns/`. The corresponding `<chat number>.json` also provides data for the chat list.

Quit the app before copying its data. Back up the app data directory and the project's source files separately. To access a restored chat, select the original working folder or reconnect it through **Project Settings…**. Keep `projects.json` together with `agent/` so that multiple projects sharing a folder retain their own histories. Restore the app data before launching on another computer, then check the server executable and model paths.

#### Add read-only reference folders

In **AI Chat**, select the project and choose **Project Settings… → Add Reference Folder**. Pick a folder such as a library beside the project, name it `library`, and save. You can add several references.

Ask: “Read `src/parser.rs` in the `library` reference folder and explain how the working project uses it.” The model can pass the name in a tool's `root` argument and list, search, or read relative paths inside it. File changes and development commands still use the working folder.

#### Delete chats or archive projects

- **Delete Chat…** removes the selected chat from the active list.
- **Archive Project…** collects the chat index, project settings, each chat JSON, split per-turn prompt/reply/tool records, run settings, and reference configuration in one space-efficient `.tar.gz`. It validates the gzip stream and stored paths before removing expanded app data. The working and reference source folders stay in place.
- Select a project marked **(Archived)** in the sidebar and choose **Restore Project…**. MokujiCode extracts the archive to a staging area, restores the files, then removes the compressed copy after restoration succeeds.
- **Delete Project…** removes the project's chat records and settings from the list. Deleted chat and project data moves to `agent/deleted/`.

Before confirming, check the name, stored size, and last modification time when available. The source files in the working and reference folders stay in place. Stored records in `agent/deleted/` still occupy disk space.

## 5. Advanced use: the development loop and long chats

Review replies, apply changes, build or test the saved code, and use the results to guide the next revision. This chapter covers that loop, isolated Python execution, and keeping track of long chats.

### Review a document or code independently

In Edit, select the lines to check or clear the selection for the entire document. Choose **AI → Independent Document or Code Review…**. Check the file and starting line, select the review type, and enter the expected behavior. The model receives the review instructions and this material, including unsaved edits. Chat history, summaries and tools stay outside this request. The result opens as a separate Markdown document. Copy the findings you accept into the development chat.

### Check saves and repeat verification

Open **Hooks…** in the AI Chat sidebar. Each project starts with all three options off. Enable the checks you want and save. The save check counts lines with trailing spaces or tabs and checks the final newline. The other options record the first error from a failed verification build and the tool success and failure counts at the end of a turn.

* When the model requests `save_file` for a modified project document, check the path and text before choosing **Save This Version**, even with automatic application enabled. The save check runs after a successful write through this tool or through Save and Verify. Ordinary editor saves and applying proposals use separate paths.
* On macOS, register build and test steps, select a chat, and open **Verify… → Save and Verify…**. Check the files preselected from the latest applied proposal, inspect the text and commands, then confirm. With no files selected, the app uses the files on disk. A changed file stops the operation. A failed build stops the test step. Inspect the verification history after fixing the error to see which diagnostics disappeared or appeared. Choose **Attach Result to Prompt** on a past run to append its status and the end of its log to your draft. Check the text before sending.

### Use build, run, and test results for the next revision

The app runs isolated commands on macOS. On Windows and Linux, you can use the registered steps as a reference, run them in an external terminal, and paste the results into AI Chat. The model can request `run_python` on systems that meet the requirements under [Run generated Python code](#run-generated-python-code).

#### Let the model request a build or test (macOS)

1. Register at least one **Development Steps…** entry. For Rust library tests, use `cargo`, arguments `["test","--offline","--lib"]`, working directory `.`, and a 120-second timeout.
2. Ask AI Chat to test the saved version, investigate failures, and propose a fix. The model can request `run_command` when the sandbox is available.
3. In **Review AI Command Request**, check the executable, arguments, directory, and timeout. The model can adjust the registered arguments. Code executed in the sandbox can modify project files. Select **Run Once** to approve. **Do Not Run** or Esc tells the model that the command was skipped.
4. The app returns the exit code and the last 16 KiB each of stdout and stderr to the model in the same turn. Each subsequent test needs fresh approval, even with automatic saving and continuation enabled.

#### Register project commands

Open **Development Steps…** and select Build, Run, or Test. Enter one executable and a JSON array of arguments for each step. Use a project-relative working directory, with `.` for the root, and a time limit of 1–600 seconds. Save an empty executable field to clear that step.

For example, to build `hello.c` at the project root on a Mac with Command Line Tools, check your compiler and SDK paths before entering the settings below.

**Build**

- Set **Executable** to `/Library/Developer/CommandLineTools/usr/bin/clang`.
- Enter the **Arguments** JSON array shown below.
- Set **Working Directory** to `.` for the project root.

```json
[
  "-isysroot",
  "/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk",
  "hello.c",
  "-o",
  "hello"
]
```

**Run**

- Set **Executable** to `./hello`.
- Enter `[]` in **Arguments**.
- Set **Working Directory** to `.`.

**Test**

- Select the project's test executable.
- Enter the test target or options as a JSON array, such as `["parser"]`.
- Choose the working directory within the project that the executable expects.

Arguments are passed as individual values. Register separate steps to run separate commands. In-app execution restricts network access. Prepare the tools and dependencies beforehand. Tools such as Cargo that need the home directory or a dependency cache may need to run in an external terminal, depending on the environment.

#### Save, then run one step at a time

1. Apply and save the proposals you want. Use **File → Save** for manual edits.
2. Open **Build, Run, Test…** and select Build.
3. Check the executable, arguments, working directory, and time limit, then choose **Confirm and Run**.
4. If the build succeeds, select Run or Test and confirm that command.
5. Read the exit code, standard output, and standard error. For long output, the app displays the last 16 KiB of each stream.
6. Use **Cancel** to stop an active step. A timeout or cancellation is shown in the result.

#### Attach the result and repeat the verification

Choose **Attach Result to Prompt** to insert the command, exit status, and recent output. Review it and add the next instruction. For example:

```text
Use the test result above to investigate the failing case.
Read the current saved files and propose the relevant diff in Changes.
```

Review and save the next proposal, then rerun the same test. Check that the original failure is resolved and that relevant existing behavior still passes.

#### Try the workflow with a small C project

1. On a Mac with Command Line Tools, register an empty practice folder and ask for a new `hello.c` that prints one line containing `hello` and exits with code 0.
2. Review and save the proposal in **Changes**. If needed, refresh the file list on the editor page to confirm the destination.
3. Register the Build and Run commands shown above. Build the file, then run `./hello`. Verify that the exit code is 0 and the output is one line containing `hello`.
4. Choose **Attach Result to Prompt** and ask for a new proposal that prints the first argument when one is provided.
5. Review and save the proposal, then rebuild. Run once with no arguments and once after setting the Run arguments to `["world"]`. Compare the expected outputs `hello` and `world`.

For a project with an automated test command, register it as Test and attach the failing test name and output when requesting the next change.

### Run generated Python code

Select **Auto-approve Python** in AI Chat to approve Python runs with a working directory inside the project for the current request. You can also select **Auto-approve subsequent Python runs for this request** in the confirmation dialog when running a script. Clear the checkbox during execution to require approval again. The option resets when the request ends. Scripts can modify project files inside the sandbox, so review the resulting changes.

When the sandbox is available, a model request to use `run_python` normally opens a confirmation dialog before execution. Review the working directory, time limit, and full source, then choose **Run Python** to proceed. Choose **Do Not Run** to return that decision to the model and continue the chat. Use `file_info` and `read_file` for file counts and reading; Python is not needed for those operations.

Python starts with `-I -B` inside an OS sandbox with network access disabled. macOS and Windows pass the code in a temporary file. Linux passes it through standard input. Temporary data is removed after execution. The app retains up to the last 16 KiB of standard output and standard error.

| OS | Requirements and access |
| --- | --- |
| macOS | Seatbelt and Python 3. The project and temporary directory are writable. `.git`, `.codex`, `.agents`, `.aws`, and the app bundle are protected. |
| Linux | Python 3 in a standard location under `/usr`, `/bin`, or `/opt`, bubblewrap (`bwrap`), and usable user namespaces. Network and other namespaces are isolated. The project and temporary directory are writable; the home folder is not exposed, and protected folders such as `.git` are hidden inside the sandbox. See [bubblewrap](https://github.com/containers/bubblewrap). |
| Windows | Windows Sandbox and its CLI (available starting with Windows 11 24H2), plus a standard CPython 3 installation. Python is shared read-only; the project and temporary job folder are shared with write access. Networking is disabled. |

On Windows, the whole project is shared as a writable folder, so Python changes are reflected in the host project. Review the source and target before approving it. If Python or the OS sandbox is unavailable, the app does not expose the tool to the model; it never falls back to unsandboxed Python. See Microsoft's [Windows Sandbox CLI](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-cli) and [configuration and mapped-folder documentation](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-configure-using-wsb-file).

#### Linux prerequisites

`bubblewrap` (`bwrap`) is a low-level tool that builds per-process Linux namespaces and mount views without running as root. Before exposing the Python tool, MokujiCode tries a short isolated launch to verify that the kernel permits the required user namespace. A distribution or administrator policy can disable user namespaces, so installing the package alone might not satisfy this requirement. After an administrator enables the facility, restart the app.

At runtime, MokujiCode creates a separate network namespace, exposes the system Python and required system directories read-only, and makes only the project and a dedicated temporary directory writable. The host home directory is not exposed. Python is discovered in `/usr/local/bin`, `/usr/bin`, `/bin`, `/opt/python/bin`, or `/opt/conda/bin`, as `python3` or a versioned executable. A Python installation found only elsewhere is outside the current automatic discovery paths.

#### Windows prerequisites

Windows Sandbox starts a temporary virtual environment inside Windows. Ordinary changes inside it are discarded when the sandbox closes. MokujiCode manages it with the `wsb` CLI available starting with Windows 11 24H2. Windows Sandbox is supported on Windows Pro, Enterprise, and Education editions, and is not supported on Windows Home. Enable the Windows Sandbox optional feature and hardware virtualization in BIOS. If Windows itself runs inside a virtual machine, nested virtualization is also required. Microsoft's prerequisites include at least 4 GB of RAM, 1 GB of free disk space, and two CPU cores. See Microsoft's [installation requirements](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-install) and [supported editions and isolation overview](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/).

Python installed on the host is not automatically visible inside Windows Sandbox, so MokujiCode maps a standard CPython installation read-only. It also maps the project and a temporary job folder; the project mapping is writable so Python changes return to the host. Since `wsb exec` does not provide process I/O, the runner returns output through a result file in the temporary mapped folder. MokujiCode closes the sandbox and removes temporary files after execution.

Therefore, **Python alone is not enough on Windows**. A supported edition, the Sandbox feature, virtualization, the `wsb` CLI, and a standard CPython installation must all be available. MokujiCode checks `wsb list` and the Python installation before offering the tool. Organization policy or virtualization settings can still prevent a new sandbox from starting; the app reports that as an execution error. Windows Sandbox enables networking by default, so MokujiCode passes a configuration to `wsb start --config` that disables networking.

### Manage context in long chats

#### Inspect the summary boundary

See [Read input, output, and run limits](#6-read-input-output-and-run-limits) for the token limits used by compaction.

Open **Context** for the current and previous summaries, the boundary, and the verbatim history after it. If the boundary is turn 17, the summary covers turns through 17 and completed turns from 18 onward are sent verbatim. The original transcript remains available in the chat.

The app considers automatic compaction above 75% of the normal input limit. It looks for the earliest boundary that brings the next input down to about 66% of the limit, retaining at least the newest completed turn and the current task. For ordinary compaction it counts the resulting input and adopts a shorter version that fits.

The model is asked to retain requirements and corrections, findings, decisions and reasons, failed approaches, save and verification status by artifact, and remaining work. Rebuilding uses saved calls and results even after a mid-turn summary. For older operations saved only as excerpts, the app uses those excerpts.

The before-and-after token counts compare ordinary requests assembled at compaction time. They are different from the transcript's file size, the length of the summary alone, and the original material sent to generate it.

#### Compact now, rebuild, or use a previous summary

| Action | When to use it | What it does |
| --- | --- | --- |
| **Compact Now…** | You want to summarize older turns since the current boundary before the automatic threshold. | Choose a boundary in **Summarize Through** after the active boundary and before the latest completed turn. The app normally updates the existing summary through that point and saves a shorter version. |
| **Rebuild from Original History…** | You want to recover omitted details or apply new notes to turns already summarized. | Keeps the latest completed turn verbatim. Builds a new summary from the saved transcript through the selected turn and adopts it if the next input fits. |
| **Use This Summary** | You want a saved summary version that contains details useful to the next request. | Sends the chosen summary and the original turns after its boundary. |

If the rebuild exceeds the server's context window, move the boundary earlier and retry. The UI shows when the app is counting tokens and when the server is generating the summary. **Cancel** leaves the previous summary active.

#### Add summary notes

Open **Summary Note** above the conversation, choose the turn and note, and save. You can also use the control at the end of each turn. **Important** prioritizes the turn in the next summary and shades it pale yellow. **Exclude** omits the turn from new summary material and shades it gray. Use **Clear Note** in the dialog or **None** on the turn to remove the note.

Changing notes within the summarized range triggers reconstruction from eligible original turns at the next automatic revision. To apply changes immediately, use **Rebuild from Original History…**. An excluded turn remains visible in the transcript, and turns eligible for verbatim inclusion after the boundary are still used for ordinary chat.

#### Resume after cancellation, timeout, or an output limit

**When an output limit appears**, check the character counts for Thinking and the answer, plus the counts of tool requests and accepted proposals. “Automatic retry 1/2” means the app is making the first of up to two extra requests for this user turn. The status line keeps the retry count visible while the model responds.

When retrying a smaller change, the app requests `low` reasoning effort if the server advertises support. It keeps any lower setting and leaves your normal chat preferences unchanged. Check the proposed change before applying it.

The app checks complete calls normally. If the model returned only reasoning or incomplete arguments, the app requests a smaller step. For multiline answers, the app resumes from the last newline and checks for overlapping lines. During recovery of a large code change, review one small proposal at a time. Apply and save it in Changes, then send a follow-up request. Retries require sufficient input space and time, and stop once the app has accepted a proposal for this turn. Check **Changes** and the join between answer fragments before using the result.

A follow-up such as “It works, please proceed” also carries recent proposal states and change excerpts as background. The current request takes priority.

If a request stops before completion, send a follow-up request in the same chat. The app uses the original prompt and selected code, latest stop reason, partial response, and available tool excerpts. After several interrupted attempts, it still refers to the original request. The resumed turn displays its originating turn number.

If there are pending proposals, review them first. After you apply one, the next request can include its current status. A new prompt with a specific, different goal starts a new task.

Long chats initially display the most recent 40 turns. Use **Show Earlier Turns** at the top to load 40 more at a time.

## Record work from the Git menu

The system **Git** menu works independently of the model server and AI requests. Select a project in the AI Chat sidebar first. The same project's Git menu is also available from the editor. Git must be installed on your computer.

| Menu item | What it does |
| --- | --- |
| **Create Repository…** | Select the project root or an existing subfolder and approve Git initialization. A repository created in a subfolder is also registered with the project. |
| **Add Repository…** | Register an existing Git repository inside the project. |
| **Select Repository** | Choose a registered name and project-relative path. The checked entry is your current target. `project` refers to the project root. |

Switching repositories keeps the same chat, context, and Changes workspace. Approval dialogs show the target as **Git · app**, for example, together with its full path. When several repositories are available, the model selects one explicitly in the Git tool arguments.

### Save your work and commit it

1. Choose **Git → Show Status…** to check the branch and the untracked, unstaged, and staged files. A file can appear in both change groups if you edit it again after staging it.
2. Review and save AI proposals in **Changes**, or save your own edits in the editor. Build and test, then choose the work to record.
3. Choose **Git → Stage Files…**, select the saved files, and approve. The menu stages the full saved contents of each selected file. Use a terminal or Git client to stage selected lines, deletions, or files with Git filters.
4. Choose **Git → Commit…** and enter a message. Review the branch and complete staged diff in the next dialog, including files staged earlier. Approve to record the commit and see its ID. If the staged diff or parent changed, review the updated diff.
5. If Git asks for your name or email, configure `user.name` and `user.email`. Use an external Git client when the project requires Git hooks or commit signing.

### Edit ignore rules

Choose **Git → Edit .gitignore** to edit the selected repository's ignore rules. If the file is missing, the editor opens an empty document with a suggested name and folder for the first save. Saving creates the file. For example, add `.build/` on a line of its own to ignore untracked Swift build output. Save, stage, and commit `.gitignore` to record the rules in history.

#### Work with branches from the Git menu

1. Choose **Git → Select Repository**. If the project has multiple repositories, check the selected entry and the path shown in the confirmation.
2. Choose **Create Branch…** and enter a name to create a branch at the current commit. To move to it afterwards, choose **Switch Branch…** and select it from the list.
3. Choose **Merge Branch…** and select the branch to bring into your current branch. To merge `feature/ui` into `main`, switch to `main` first.
4. Select **Review Operation…**, check the repository, both branches, and the commit IDs, then choose **Run Once**. Resolve unsaved edits and working-tree or staged changes before switching or merging. If Git finds a conflict, the error dialog lists the affected paths relative to the repository. The app preserves the branch, staging area, and working tree.

For content conflicts in regular text files, choose **Resolve Conflicts…** from the conflict dialog. Review the current and incoming versions in the diff. For each file, choose **Use Current**, **Use Incoming**, or edit the draft and select **Use Edited Text**. The final approval creates a merge commit with both parents. Closing the workflow early preserves the branch, staging area, and working tree. Use a terminal or Git client for binary, rename, or deletion conflicts.

#### Work with branches in AI Chat

- **You** specify the repository and the operation. For example, ask “Create `feature/ui` from the current branch in `app`, then switch to it.” The app asks you to approve the creation and the switch separately.
- **The model** can inspect local branches with `git_branches` and request `git_create_branch`, `git_switch_branch`, or `git_merge`.
- **The app** shows the repository name and path, the current and target branches, and both commit IDs. It rechecks the state after approval. Before switching or merging, save any open edits and resolve untracked, unstaged, and staged changes.

To merge, first switch to the **receiving branch**. For example, ask “In `app`, switch to `main` and merge `feature/ui` into `main`.” In the merge confirmation, **Current** receives the changes and **Target** supplies them. If Git finds a conflict, the app stops and preserves the branch and working tree. You can use a terminal or Git client to resolve conflicts or push to a remote.


## 6. Read input, output, and run limits

The saved history size in bytes includes items such as Thinking, stop information, diffs, and settings. The model's input token count measures the assembled request, which can contain the prompt, selected history, system instructions, tool definitions, and current tool results. The upper status shows the current input count and limit.

| Term | Meaning |
| --- | --- |
| Context length | The server's token window for input and generation. The app divides it by the number of parallel slots to obtain a per-slot window. |
| Output limit | The limit for a single model generation. Tool rounds can result in several generations within one user request. |
| Thinking budget | The reasoning setting passed to the server when enabled. Behavior depends on the server and the model. |
| Normal input limit | The per-slot window minus the effective output budget and a safety margin. |
| Cumulative input | Input tokens sent for generation over the whole request, including any summary generation within it. |

In this manual, **input token window (Token Budget)** means the token capacity available to the next model input. “Budget” refers to token capacity, not money. For each tool result, the app checks both the normal input limit and the remaining cumulative input allowance.

For example, a 65,536-token context with one slot, an 8,192-token output limit, and a 256-token margin leaves 57,088 input tokens. The effective output limit is the smaller of the profile's value and one quarter of the per-slot context length, with a minimum of 128 for that context-based cap. Long Thinking can reach a generation limit before the reply body starts. Changing a profile's output limit and changing a project's run limits are separate operations.

### Change when a request stops

The cumulative input limit covers the sum of the inputs sent for generation after you submit one request. Ten model requests with 30,000 input tokens each use about 300,000 tokens in total even when each request fits the normal input limit. The app uses this budget to limit repeated exploration and leave room for a proposal or final reply. KV cache reuse can speed up input processing. The cumulative count measures the whole input sent for each generation.

Open **Run Limits…** in the project sidebar.

| Setting | Default | Allowed range |
| --- | ---: | ---: |
| Tool rounds | 128 | 1–200 |
| Elapsed time | 3,600 seconds | 1–14,400 seconds |
| Cumulative input limit | 0 (unlimited) | 0–20,000,000 tokens |
| Repeated identical failures | 3 | 2–20 |

The elapsed timer pauses while a tool waits for your approval. The app records the wait separately. From the third Python or command check since the last recorded save, it asks the model to review the evidence and specify a new condition before checking again. Further checks remain available.

**KV cache diagnostics**　Expand **Performance measurements** below a reply to compare token counts, timings and finish reasons by generation, followed by tool results and durations. A dash indicates missing data. Open **Raw data (JSON)** for the fields below. In each generation, `stream.timings.cache_n` counts reused tokens and `prompt_n` counts newly processed tokens. In `cache_trace`, compare `phase`, `common_messages`, `first_difference.position` (one-based) and `tools_changed`. With `reuse: zero`, a managed server can supply up to 16 diagnostic events in `server_log` from the last 16 KiB received during generation. Concurrent requests can contribute events. A missing cache count appears as `unreported`.

Projects saved with the previous defaults (50 rounds, 3,600 seconds, unlimited cumulative input, and three repeated failures) use 128 rounds for new requests. You can still enter and save 50 rounds in **Run Limits…**.

An identical failure matches the tool name, arguments, and reason. A response can include up to four tool requests. MokujiCode runs requests one at a time, adds each result to a candidate next input, and counts it with the server's `input_tokens` API. It makes one lightweight counting request per result; this does not start another model generation. The app uses the normal input limit, or the remaining cumulative input allowance if an enabled cumulative limit leaves less room. The app also keeps about 10% of that limit (normally 256–4,096 tokens, up to half for a very small limit) in reserve. When the candidate reaches the reserve threshold, later requests are left unexecuted and receive short deferred results. If one read result alone exceeds the hard limit, its body is withheld and the model is asked to retry with smaller line ranges or a narrower search. This lets a response containing a 1,000-line read return only what fits, defer later requests, or split the read into smaller ranges. Large Python results keep their execution state while stdout and stderr are shortened. Every tool-call ID still receives a matching result, so the model can continue in the same request with the completed results and clear deferral reasons.

If the model returns more than four requests, MokujiCode keeps and processes the first four without failing the whole response, then asks it to inspect remaining targets in the next response. Normal investigation continues automatically in the same request, so you normally do not need to type “continue.” If the run pauses for a Change or folder approval, MokujiCode saves the executed requests, results, and pending requests; after reviewing the proposal, send a follow-up request to resume the original task with those results. The chat displays tool rounds and elapsed time while the request runs and records the final values. If the model repeats a failed read, narrow the request to the target path and line range.

### Switch from exploration to the final reply

When a cumulative limit is enabled, the app ends exploration if the remaining allowance cannot cover about two more requests at the next request's size plus a margin. For a qualifying review of a single named file, it also switches to the final reply after reading every line of the same revision. If the final input exceeds the per-request limit, it prioritizes the requested document and tries removing older tool requests and their results together, then counts the input again.

## Menu and button reference

| Control | Where to find it | Use |
| --- | --- | --- |
| **New**, **Open…**, **Save**, **Save As…** | OS **File** menu | Open and save editor documents |
| **AI Chat**, **Edit**, **Markdown Preview** | Mode controls and **View** menu | Switch workspaces |
| **Server Settings…**, **System Prompts…** | OS **AI** menu | Manage servers and model instructions |
| **＋ Project**, **＋ Chat** | AI Chat sidebar | Register a working folder or start a separate session |
| **Start**, **Stop**, **Logs** | **LLM Server** in the sidebar | Start, stop, and inspect the managed server |
| **Changes** and **Open Reply** | AI Chat | Review file proposals or read the reply as Markdown |
| **Context** and **Summary Note** | AI Chat | Inspect and update the active summary and its source notes |
| **Run Limits…**, **Development Steps…** | AI Chat sidebar | Set project budgets and save development commands |
| **Build, Run, Test…** | AI Chat sidebar | Review and run a registered step on macOS |

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| The server fails to start | Check the executable, model path, working directory, and port. If it exited, open **Logs**. |
| The server connects but input counting fails | Check the active host and port and support for `POST /v1/chat/completions/input_tokens`. |
| The model returns code in a reply without a proposal | Give the relative path and ask for a proposal in **Changes**. Verify tool calling and the chat template. |
| Search or read output is incomplete | Narrow the search. Get the file's line count with `file_info` and request ranges. |
| A second diff fails to apply | Check the open editor tab and current disk file. Recreate the pending proposal from the latest text when revisions or ranges overlap. |
| A new file needs a parent folder | Approve the folder proposal, then ask the model to continue with the original file path. |
| A build or test fails | Check its working directory, argument array, and installed dependencies. Attach the exit code and error output. |
| A response stops early | Check its stated stop reason and output, input, or elapsed-time limits. Continue in the same chat to carry over the work. |
| A rebuild exceeds the context window | Choose an earlier boundary, or compact older turns in stages starting from the current summary. |
| Moving the folder shows a different chat | Select the original project and link the moved folder through **Project Settings…**. |

### Read llama-server logs

Open **LLM Server → Logs** for a server started by the app. Compare the recent server output with the status in AI Chat.

- During startup, check for a missing model, invalid argument, or an unavailable port.
- During a chat, `prompt eval time` reports input evaluation and `eval time` reports generation, on server builds that show those fields.
- During a summary, the server evaluates the supplied history and generates the summary. For a rebuild, compare the original history selected by its boundary with the size of the ordinary request that will use the result.

See **Run generated Python code** for the OS-specific requirements of the Python tool.

**Custom launch command** can be enabled in the server settings for each preset. Enter the executable on the first line and each argument on its own line. Paths with spaces need no quotes. All generated launch arguments and additional arguments are replaced by this list. Set the connection host and port to match the server arguments. The working directory still applies. Commands run directly without shell expansion. To use shell syntax, explicitly launch a shell with its arguments.

In Server Settings, select a saved slot and choose a destination to copy its saved settings. Copying to an occupied slot asks for confirmation before overwriting. Delete Slot removes the selected saved settings after confirmation. Save any edits before copying. If the selected active slot is deleted, the first remaining saved slot becomes active.

### Correction targets and outstanding checks

When an earlier fix is insufficient, describe the target and remaining symptom. The app supplies recently applied proposals. The model selects an ID when it identifies the same defect. Repeated corrections to that ID prompt the model to reconsider the cause.

When the model registers acceptance items, the app assigns an ID to each. Saved items remain unverified until a check of the saved implementation returns the matching ID, a passing result and evidence. A subsequent save requires rechecking. Review test results and visual observations for their respective scope.

The app displays its recorded work report. The standard prompt asks the model to explain rationale, user impact, evidence and remaining issues in its own words, omitting copies of the report.
