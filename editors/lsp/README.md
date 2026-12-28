# Qwain Language Server

Open a Qwain buffer and hover over a parameter to see its type. Put the cursor on a call to a local function and ask your editor to go to its definition. A syntax or type error appears as a diagnostic on the affected line.

## Run the server

Use Node.js 22 or later. Set your editor's language ID to `qwain` for `.qw` and `.qwain`. Configure an [LSP](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/) client to start the following process over standard input and output. Use absolute paths to the script and a trusted CLI.

```sh
node /opt/qwain/editors/lsp/server.cjs --cli /opt/qwain/qwain
```

On Windows the executable is `qwain.exe`. Keep the unpacked directories together. The server imports the same small [CLI bridge](../vscode/src/core.cjs) used by the VS Code extension. It runs without a VS Code process or npm dependencies. The [VSIX](../vscode/README.md) already handles diagnostics directly, so use one integration per editor.

The server accepts full document updates. It keeps up to 32 open buffers of up to 64 KiB each. By default each analysis runs `qwain ide inspect` over stdin. The server never opens document URIs, runs program examples or applies edits. Changes cancel work on older versions. Single-file mode includes built-in modules.

## Follow project imports

With the [Qwain editor kit](https://github.com/Qwain-Language/qwain/releases), append `--project /absolute/path/to/examples/league` to the server command. The directory must contain a saved `qwain.toml`. Append `--entry history` to use the archive. Choose a trusted folder when you start the server. Client requests cannot change this root.

The CLI reads the selected entry and declared modules. Unsaved application buffers override the matching files. The CLI checks pinned modules against `qwain.lock`. Run `qwain deps restore` yourself if a module is missing. The server rejects edits to pinned buffers. Closing a buffer restores the saved version. To refresh after an external edit, have the client send `workspace/didChangeWatchedFiles` for `qwain.toml`, `qwain.lock`, `*.qw` and `*.qwain` changes. The editor sees the full local project regardless of `agent.read`. The server keeps an analysis session for up to two idle minutes. Each update sends a complete snapshot. The server requests only changed index entries over that connection. It rebuilds caller references on each update and requests a complete index after a restart. The LSP server never starts a test session.

For an open-buffer project, omit `--project` and pass the entry file URI in the client's `initialize` request.

```json
{ "initializationOptions": { "qwainEntry": "file:///work/league/main.qw" } }
```

Open the entry and the imported Qwain files under its directory. The server sends their current text in one `qwain ide project` request. It uses [the shared index](../../docs/projects.md) for definitions, references and hover information on imported functions and records. An edit or close invalidates pending lookups on all members. Closing the entry returns the remaining buffers to single-file mode. Quick fixes require single-file mode. Rename is local and rechecks the whole project.

## Local actions

Try `examples/records.qw` in the bundle. Hover over `..person` in `debut` to see where each field comes from. Removing the plus before `score: 0` gives you a quick fix if Core can type check the entire corrected document. A conflict with an existing field requires a decision from the author.

In `examples/stream.qw`, follow `add` in `runtime.files.fold_lines` to the function that handles a line. Rename it to `add_amount` and the editor updates both its declaration and its use in `main`. Hover over `create` to see the output requirement. These requests leave the input and output files untouched.

Document symbols list local declarations. The server can rename unambiguous locals, private functions and their parameters in a fully typed document. Renaming a parameter from `team` to `club` expands `+team` to `+team: club`. Member lookup and cross-file rename are outside this preview. The server returns a versioned `WorkspaceEdit` for a quick fix or rename. Clients should discard edits for older versions.

## Build the editor kit

From the repository root, install the test dependencies and packaging tool separately. Both installations use lockfiles. The packager needs Python 3, Rust and Node.js. Choose a new output directory.

```sh
npm --prefix editors/vscode ci --ignore-scripts
npm --prefix tools/vsce ci --ignore-scripts
python -B tools/package_editors.py --out target/editor-bundle --cli-out target/cli-bundle
```

The optional `--cli-out` packages the same executable in a smaller CLI archive. The editor output includes a VSIX, checksums and a platform archive containing that VSIX, the server, its CLI and sample files. Look in `build.json` for the versions and the source commit when built by GitHub Actions. The packaging test starts the server from the extracted archive and talks to it over stdio.
