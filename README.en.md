# MokujiCode

[日本語](README.md) · [English manual](MANUAL.en.md) · [MokujiAgent](https://github.com/jun-mizutani/MokujiAgent)

**A cross-platform editor and local AI coding agent for macOS, Windows, and Linux.**

![MokujiCode](src-tauri/icons/128x128.png)

“When a settings file fails to load, show me which line caused the error.” You can start with that request even if you have no idea which file to edit.

In MokujiCode, the model can search your project, read the implementation and tests, and propose a patch. Review the diff, adjust the code yourself if needed, and save it in the same window.

**Curious about how your local model works?** Change server settings or system prompts, then compare the actual requests, tool calls, and input processing times. [Try a controlled comparison](#explore-how-your-local-model-works).

<!-- Screenshots: AI Chat, change review, editor and Markdown preview -->

## Why MokujiCode?

Built with Tauri and Rust, MokujiCode gives you the same editor and chat workflow across three operating systems. You can edit on a laptop while a machine with more memory runs the model.

[llama.cpp](https://github.com/ggml-org/llama.cpp) runs the model through `llama-server`. Run both the app and the server on your computer to process code and conversations locally. Projects and chat history stay in the app when you switch models.

## Features

| Task | How it works |
| --- | --- |
| Work from a specification | Use tabs, a heading outline, search and replace, keyboard macros, and Markdown preview. Attach selected code to a prompt. |
| Trace a dependency | The model can search files and read specific lines. Add a sibling library as a read-only reference folder. |
| Review a patch | Inspect new files, individual edits, or a group of changes spanning several files. |
| Get an independent review | Send selected code or a document and your review criteria to the model in a separate request that omits the development conversation. |
| Work with Git | Register multiple repositories in a project, inspect diffs, stage files, commit, switch branches, and merge. |
| Switch environments | Save up to eight model and server profiles. Choose the interface language and the model’s reply language independently. |

## Develop with the model

Try asking for a UI change and a regression test together.

> When parsing a settings file fails, the app only says “Load failed.” Show the cause and the line number. Add a test for invalid input and preserve the behavior for valid files.

1. **Investigate.** The model searches for the error message and follows the code from the parser to the UI. The app returns search results and relevant lines directly to the model.
2. **Review.** Open **Changes**. Check that the UI uses the line reported by the parser and that the test checks the expected line.
3. **Save.** Choose **Apply and Save** to accept the patch. To refine the wording first, apply the edit to the existing document and save it from the editor.
4. **Test.** Run the tests against the saved files. If a test reports “expected line 3, got line 2,” use that result to ask the model where line numbering starts.

On macOS, register a test under **Build Steps**. When the model requests it and you approve, the app returns the exit code and output within the same chat turn. The model can then propose a follow-up fix. On Windows and Linux, run the command in a terminal and paste the result into the chat.

## Explore how your local model works

Ask the same model to fix a settings error twice. One run may produce a patch quickly while the other spends several minutes reading files. Where did the time go? Compare the server log, the requests the app sent, and the tools the model called.

### Configure and monitor the server

Start and stop a local `llama-server` from the AI Chat sidebar. Open **Log** to see recent output. If a model fails to load, check the startup messages for file paths and memory allocation errors. For a remote server, inspect the log on the machine running it.

Use the eight profile slots to compare configurations of the same model. Copy a profile and vary one setting at a time, such as context length, maximum output, or the thinking budget on supported servers. You can also specify the full launch command by entering the executable and each argument on separate lines.

When the server reports these timings, you can distinguish two parts of the wait.

| Server log entry | What the server spent time doing |
| --- | --- |
| `prompt eval time` | Processing input such as conversation history and source code |
| `eval time` | Generating output, including reasoning and the reply |

### Inspect individual generations in a turn

A **turn** starts when you send a request and ends when you receive the answer. If the model requests a search, the app sends the results back for another generation. A single turn can involve several calls to the model.

Expand **Performance measurements** below a reply to inspect individual generations in that turn. Follow tool names and arguments alongside input token counts, tool rounds, and elapsed time to see which file reads expanded the input.

Open **Context** to inspect the content of requests recorded since the app started. For example, compare the requests before and after a search to check whether the results included the line that caused the error. To inspect the history that carries over, review the active summary and the original turns that follow it.

When the server supplies timings, you can also see **tokens reused, tokens newly processed, and input processing time**. Even a long conversation can require little new computation when the server reuses most of the input.

### Customize system prompts by task

A system prompt contains instructions the app sends alongside your request. Open **AI → System Prompts…**, choose a task and language, and edit the text. Here are four instructions you can try.

| Task | Example instruction |
| --- | --- |
| Chat | Before proposing a patch, identify the file and line that explain the failure in your reply. |
| Context compaction | Keep each input that reproduces the error together with the expected message. |
| Rebuilding a summary | Distinguish the original requirements from later corrections and state the current specification. |
| Independent review | Look for off-by-one errors in line numbers and suggest a test that would catch one. |

Prompts are shared across projects and models. The interface language determines which language version the app uses. Edits take effect on the next matching request. After an experiment, restore the default for just that task and language.

### Compare two instructions on the same task

1. **Hold the setup constant.** Use the same model and saved files. Turn off automatic application of changes.
2. **Record a baseline.** In a new chat, send the settings-file request above. Note what the model read before proposing a patch and which test it suggested.
3. **Change one thing.** Add the example chat instruction above. Open another new chat in the same project and send the same request. Check the recorded request to confirm the instruction was included.
4. **Compare the results.** Did the model identify the right line? Did it read the same range repeatedly? Does the proposed test reproduce the bug? For timing comparisons, check cache reuse and repeat each configuration several times.

## How long conversations work

Suppose your next request is “Show the column number too.” To continue, the model needs to know what it already examined, which edits you saved, and what still needs testing. The app assembles that information with your request. Together they form the model’s **context**.

- **During investigation**, the app keeps tool calls, results, and decisions recorded in replies in their original form while space permits. As the input approaches its limit, the app can ask the model to summarize work in progress.
- **On the next turn**, the app connects each proposal ID to its application record. The model can see which changes you saved after it wrote its reply.
- **As history grows**, the app summarizes older turns and keeps recent turns verbatim. Original records stay on disk. If an important requirement drops out, open **Context** and rebuild the summary from the original conversation.

### Choose what carries over

Suppose you agreed in turn 3 that the UI should number lines from 1 and tested that behavior in turn 5. In **Summary Notes**, mark turn 3 as important. You can also exclude an abandoned experiment from the material used for summarization. Both turns remain in the original history.

Choose turn 5 as the **summary boundary** to summarize through turn 5 and keep turn 6 onward verbatim. Compact early or rebuild from the original conversation if the relevant turns were already summarized. Compare versions to see whether the one-based numbering rule survived, then select the version to use next.

The before and after token counts describe the input for a subsequent normal request. Check both how much space you saved and which requirements the summary retained.

### Reducing the cost of long inputs

When successive inputs share a prefix, `llama-server` may reuse earlier computation through its **KV cache**. The app keeps shared instructions and history in a consistent order across normal requests and history compaction where possible. Adopting a new summary changes the input from that point onward, so the server may have to process that part again.

## Architecture


```mermaid
flowchart TD
    U["User"] <--> UI["Tauri · AI Chat / Editor / Markdown"]
    UI <--> A["Rust · Conversation and tool execution"]
    A <-->|HTTP / HTTPS| S["llama-server · GGUF"]
    A <--> F["Project files"]
    A <--> H["Chat history and summaries"]
    A -->|After approval| T["Build and test"]
```

The interface uses JavaScript, HTML, and CSS in [src/](src/). Rust code in [src-tauri/src/](src-tauri/src/) talks to the model, checks tool requests, accesses project files, and stores conversations.

## Decide what the agent can do

- **File changes.** Start with manual review. Enabling automatic application affects eligible proposals received from that point on. If the app detects unsaved edits or an external change, inspect the document before proceeding.
- **Commands.** Each model-requested build or test requires approval, even with automatic saving enabled. Check the executable, arguments, and working directory. The code you run can write to the project.
- **Git.** Review the target repository and operation before committing, switching branches, or merging. You can also work directly from the Git menu.

## Requirements

### AI Chat

Set up [llama-server](https://github.com/ggml-org/llama.cpp/tree/master/tools/server) and a GGUF file containing the model weights. For remote inference, install both on the server machine.

- The server must support streaming replies and input counting via `POST /v1/chat/completions/input_tokens`.
- To inspect and change files, choose a model and chat template that support tool calling.
- A remote server receives your prompts and the source text the model reads. Use a trusted LAN or VPN.

### Building from source

Install Node.js 22 or later, npm, stable Rust with Cargo, and the [Tauri 2 prerequisites for your OS](https://v2.tauri.app/start/prerequisites/).

Running model-generated Python requires Python 3 and OS-level isolation. The app uses Seatbelt on macOS, bubblewrap and user namespaces on Linux, and Windows Sandbox with the `wsb` CLI on Windows.

## Build and launch

Run these commands from the repository root.

To launch in development mode

```sh
cargo install tauri-cli --version 2.11.2 --locked
npm run dev:app
```

With the Tauri CLI installed, build a release bundle with the following command.

```sh
npm run build
```

Find the bundle in `src-tauri/target/release/bundle/`. On macOS, open `macos/MokujiCode.app` inside that directory.

## Your first conversation

1. In the AI Chat sidebar, create a project and choose its working folder.
2. Open server settings. For local inference, select the server executable and GGUF file. For a remote server, enter the HTTP or HTTPS scheme, host, and port.
3. Save the profile. Start the local server or check the remote connection.
4. Open a new chat and start with a question about the project.

> Read the README and build configuration. Suggest one test to run first and point me to the files and lines that support your recommendation.

Open the cited files in the editor to check the explanation. Select a section to ask for a specific change.

## Manual

- [Edit system prompts](MANUAL.en.md#edit-system-prompts)
- [Read llama-server logs](MANUAL.en.md#read-llama-server-logs)
- [Inspect the summary boundary](MANUAL.en.md#inspect-the-summary-boundary)
- [Set up a project and model](MANUAL.en.md#1-set-up-a-project-and-model)
- [Send a prompt, read the reply, and apply changes](MANUAL.en.md#2-send-a-prompt-read-the-reply-and-apply-changes)
- [Use the editor and Markdown preview](MANUAL.en.md#3-use-the-editor-and-markdown-preview)
- [Advanced use: the development loop and long chats](MANUAL.en.md#5-advanced-use-the-development-loop-and-long-chats)
- [Record work from the Git menu](MANUAL.en.md#record-work-from-the-git-menu)
- [Read input, output, and run limits](MANUAL.en.md#6-read-input-output-and-run-limits)
- [Troubleshooting](MANUAL.en.md#troubleshooting)

[Full English manual](MANUAL.en.md) · [日本語マニュアル](MANUAL.md)

## License

[MIT License](LICENSE) · Copyright (c) 2026-2027 Jun Mizutani

The agent tracks correction targets and outstanding checks across turns. The manual explains how to review recorded results and remaining work.
