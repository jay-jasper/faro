"use strict";

const vscode = require("vscode");
const { spawn } = require("child_process");

/**
 * Zero-dependency VS Code client for `faroc lsp` over stdio (`Content-Length` framing).
 *
 * If you prefer `vscode-languageclient`, you can replace `FaroLspClient` with:
 *   const { LanguageClient } = require("vscode-languageclient/node");
 *   new LanguageClient("faro", "Faro Language Server", { command: serverPath, args: ["lsp"] }, {
 *     documentSelector: [{ scheme: "file", language: "faro" }]
 *   });
 */
class FaroLspClient {
  constructor(serverPath, diagnosticsCollection, outputChannel) {
    this.serverPath = serverPath;
    this.diagnostics = diagnosticsCollection;
    this.output = outputChannel;
    this.proc = null;
    this.buffer = Buffer.alloc(0);
    this.nextId = 1;
    this.pending = new Map();
    this.ready = false;
  }

  async start() {
    this.proc = spawn(this.serverPath, ["lsp"], { stdio: ["pipe", "pipe", "pipe"] });
    this.proc.stdout.on("data", (chunk) => this.onData(chunk));
    this.proc.stderr.on("data", (chunk) => this.output.append(chunk.toString("utf8")));
    this.proc.on("exit", (code) => {
      this.output.appendLine(`faroc lsp exited with code ${code}`);
      for (const { reject } of this.pending.values()) {
        reject(new Error("faroc lsp process exited"));
      }
      this.pending.clear();
      this.ready = false;
    });

    await this.request("initialize", {
      processId: process.pid,
      rootUri: null,
      capabilities: {},
    });
    this.notify("initialized", {});
    this.ready = true;
  }

  async stop() {
    if (!this.proc) return;
    try {
      if (this.ready) {
        await this.request("shutdown", null);
        this.notify("exit", null);
      }
    } catch (_) {
      // Ignore shutdown errors if process already exited.
    }
    this.proc.kill();
    this.proc = null;
    this.diagnostics.clear();
  }

  request(method, params) {
    if (!this.proc || !this.proc.stdin.writable) {
      return Promise.reject(new Error("faroc lsp is not running"));
    }
    const id = this.nextId++;
    const payload = { jsonrpc: "2.0", id, method, params };
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.sendFrame(payload);
    });
  }

  notify(method, params) {
    if (!this.proc || !this.proc.stdin.writable) return;
    this.sendFrame({ jsonrpc: "2.0", method, params });
  }

  sendFrame(msg) {
    const body = Buffer.from(JSON.stringify(msg), "utf8");
    const header = Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, "ascii");
    this.proc.stdin.write(Buffer.concat([header, body]));
  }

  onData(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk]);
    while (true) {
      const sepIdx = this.buffer.indexOf("\r\n\r\n");
      if (sepIdx === -1) break;
      const headerText = this.buffer.slice(0, sepIdx).toString("ascii");
      const match = /Content-Length:\s*(\d+)/i.exec(headerText);
      if (!match) {
        this.buffer = this.buffer.slice(sepIdx + 4);
        continue;
      }
      const len = Number.parseInt(match[1], 10);
      const bodyStart = sepIdx + 4;
      if (this.buffer.length < bodyStart + len) break;
      const bodyText = this.buffer.slice(bodyStart, bodyStart + len).toString("utf8");
      this.buffer = this.buffer.slice(bodyStart + len);
      try {
        this.handleMessage(JSON.parse(bodyText));
      } catch (err) {
        this.output.appendLine(`Failed to parse LSP message: ${err.message}`);
      }
    }
  }

  handleMessage(msg) {
    if (Object.prototype.hasOwnProperty.call(msg, "id") && this.pending.has(msg.id)) {
      const { resolve, reject } = this.pending.get(msg.id);
      this.pending.delete(msg.id);
      if (msg.error) {
        reject(new Error(msg.error.message || "LSP error"));
      } else {
        resolve(msg.result);
      }
      return;
    }
    if (msg.method === "textDocument/publishDiagnostics" && msg.params) {
      const uri = vscode.Uri.parse(msg.params.uri);
      const diags = (msg.params.diagnostics || []).map((d) => {
        const range = toVscodeRange(d.range);
        const sev =
          d.severity === 2
            ? vscode.DiagnosticSeverity.Warning
            : vscode.DiagnosticSeverity.Error;
        const diag = new vscode.Diagnostic(range, d.message, sev);
        diag.code = d.code;
        diag.source = d.source || "faro";
        return diag;
      });
      this.diagnostics.set(uri, diags);
    }
  }
}

function toLspPos(pos) {
  return { line: pos.line, character: pos.character };
}

function toVscodeRange(range) {
  return new vscode.Range(
    new vscode.Position(range.start.line, range.start.character),
    new vscode.Position(range.end.line, range.end.character)
  );
}

function toLspRange(range) {
  return { start: toLspPos(range.start), end: toLspPos(range.end) };
}

let client = null;

async function activate(context) {
  const output = vscode.window.createOutputChannel("Faro LSP");
  const diagnostics = vscode.languages.createDiagnosticCollection("faro");
  const config = vscode.workspace.getConfiguration("faro");
  const serverPath = config.get("serverPath") || "faroc";

  client = new FaroLspClient(serverPath, diagnostics, output);
  context.subscriptions.push(output, diagnostics);

  try {
    await client.start();
  } catch (err) {
    output.appendLine(`Failed to start ${serverPath} lsp: ${err.message}`);
    return;
  }

  for (const doc of vscode.workspace.textDocuments) {
    if (doc.languageId === "faro") {
      client.notify("textDocument/didOpen", {
        textDocument: {
          uri: doc.uri.toString(),
          languageId: "faro",
          version: doc.version,
          text: doc.getText(),
        },
      });
    }
  }

  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument((doc) => {
      if (doc.languageId === "faro") {
        client.notify("textDocument/didOpen", {
          textDocument: {
            uri: doc.uri.toString(),
            languageId: "faro",
            version: doc.version,
            text: doc.getText(),
          },
        });
      }
    }),
    vscode.workspace.onDidChangeTextDocument((event) => {
      if (event.document.languageId === "faro") {
        client.notify("textDocument/didChange", {
          textDocument: {
            uri: event.document.uri.toString(),
            version: event.document.version,
          },
          contentChanges: [{ text: event.document.getText() }],
        });
      }
    }),
    vscode.workspace.onDidSaveTextDocument((doc) => {
      if (doc.languageId === "faro") {
        client.notify("textDocument/didSave", {
          textDocument: { uri: doc.uri.toString() },
          text: doc.getText(),
        });
      }
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (doc.languageId === "faro") {
        client.notify("textDocument/didClose", {
          textDocument: { uri: doc.uri.toString() },
        });
      }
    }),
    vscode.languages.registerHoverProvider("faro", {
      async provideHover(doc, position) {
        const res = await client.request("textDocument/hover", {
          textDocument: { uri: doc.uri.toString() },
          position: toLspPos(position),
        });
        if (!res || !res.contents) return null;
        const md = new vscode.MarkdownString(res.contents.value || "");
        return new vscode.Hover(md);
      },
    }),
    vscode.languages.registerDefinitionProvider("faro", {
      async provideDefinition(doc, position) {
        const res = await client.request("textDocument/definition", {
          textDocument: { uri: doc.uri.toString() },
          position: toLspPos(position),
        });
        if (!res || !res.uri || !res.range) return null;
        return new vscode.Location(vscode.Uri.parse(res.uri), toVscodeRange(res.range));
      },
    }),
    vscode.languages.registerDocumentFormattingEditProvider("faro", {
      async provideDocumentFormattingEdits(doc, options) {
        const edits = await client.request("textDocument/formatting", {
          textDocument: { uri: doc.uri.toString() },
          options: {
            tabSize: options.tabSize,
            insertSpaces: options.insertSpaces,
          },
        });
        return (edits || []).map((e) => vscode.TextEdit.replace(toVscodeRange(e.range), e.newText));
      },
    }),
    vscode.languages.registerCodeActionsProvider("faro", {
      async provideCodeActions(doc, range) {
        const actions = await client.request("textDocument/codeAction", {
          textDocument: { uri: doc.uri.toString() },
          range: toLspRange(range),
          context: { diagnostics: [] },
        });
        return (actions || []).map((a) => {
          const action = new vscode.CodeAction(a.title, vscode.CodeActionKind.QuickFix);
          action.isPreferred = Boolean(a.isPreferred);
          if (a.edit && a.edit.changes) {
            const wsEdit = new vscode.WorkspaceEdit();
            for (const [uriStr, edits] of Object.entries(a.edit.changes)) {
              const targetUri = vscode.Uri.parse(uriStr);
              for (const edit of edits) {
                wsEdit.replace(targetUri, toVscodeRange(edit.range), edit.newText);
              }
            }
            action.edit = wsEdit;
          }
          return action;
        });
      },
    })
  );
}

async function deactivate() {
  if (client) {
    await client.stop();
    client = null;
  }
}

module.exports = { activate, deactivate };
