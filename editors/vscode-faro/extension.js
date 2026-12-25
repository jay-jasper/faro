"use strict";

const vscode = require("vscode");
const fs = require("fs");
const path = require("path");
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

    const folder = (vscode.workspace.workspaceFolders || [])[0];
    const server = await this.request("initialize", {
      processId: process.pid,
      rootUri: folder ? folder.uri.toString() : null,
      capabilities: {},
    });
    this.tokenTypes = server.capabilities.semanticTokensProvider.legend.tokenTypes;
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

function quoteShellArg(arg) {
  return `'${String(arg).replace(/'/g, "'\\''")}'`;
}

function findFaroPackageRoot(filePath) {
  let dir = path.dirname(filePath);
  for (let i = 0; i < 6; i++) {
    if (fs.existsSync(path.join(dir, "faro.toml"))) {
      return dir;
    }
    const parent = path.dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return path.dirname(filePath);
}

function runInFaroTerminal(cmdLine) {
  let terminal = vscode.window.terminals.find((t) => t.name === "Faro");
  if (!terminal) {
    terminal = vscode.window.createTerminal("Faro");
  }
  terminal.show(true);
  terminal.sendText(cmdLine);
}

function toVscodeSymbolKind(kind) {
  switch (kind) {
    case 23:
      return vscode.SymbolKind.Struct;
    case 10:
      return vscode.SymbolKind.Enum;
    case 11:
      return vscode.SymbolKind.Interface;
    case 12:
      return vscode.SymbolKind.Function;
    case 6:
      return vscode.SymbolKind.Method;
    default:
      return vscode.SymbolKind.Variable;
  }
}

function toVscodeCompletionKind(kind) {
  switch (kind) {
    case 2:
      return vscode.CompletionItemKind.Method;
    case 3:
      return vscode.CompletionItemKind.Function;
    case 5:
      return vscode.CompletionItemKind.Field;
    case 7:
      return vscode.CompletionItemKind.Struct;
    case 13:
      return vscode.CompletionItemKind.Enum;
    case 14:
      return vscode.CompletionItemKind.Keyword;
    case 20:
      return vscode.CompletionItemKind.EnumMember;
    default:
      return vscode.CompletionItemKind.Text;
  }
}

function toVscodeWorkspaceEdit(wsEditJson) {
  if (!wsEditJson || !wsEditJson.changes) return null;
  const wsEdit = new vscode.WorkspaceEdit();
  for (const [uriStr, edits] of Object.entries(wsEditJson.changes)) {
    const targetUri = vscode.Uri.parse(uriStr);
    for (const edit of edits) {
      wsEdit.replace(targetUri, toVscodeRange(edit.range), edit.newText);
    }
  }
  return wsEdit;
}

let client = null;

async function activate(context) {
  const output = vscode.window.createOutputChannel("Faro LSP");
  const diagnostics = vscode.languages.createDiagnosticCollection("faro");
  const config = vscode.workspace.getConfiguration("faro");
  const serverPath = config.get("serverPath") || "faroc";

  client = new FaroLspClient(serverPath, diagnostics, output);
  context.subscriptions.push(output, diagnostics);

  context.subscriptions.push(
    vscode.commands.registerCommand("faro.runFile", () => {
      const editor = vscode.window.activeTextEditor;
      if (!editor || editor.document.uri.scheme !== "file") {
        vscode.window.showWarningMessage("Open a saved .faro file to run.");
        return;
      }
      runInFaroTerminal(`${quoteShellArg(serverPath)} run ${quoteShellArg(editor.document.uri.fsPath)}`);
    }),
    vscode.commands.registerCommand("faro.testPackage", () => {
      const editor = vscode.window.activeTextEditor;
      let targetDir = null;
      if (editor && editor.document.uri.scheme === "file") {
        targetDir = findFaroPackageRoot(editor.document.uri.fsPath);
      } else if (vscode.workspace.workspaceFolders && vscode.workspace.workspaceFolders.length > 0) {
        targetDir = vscode.workspace.workspaceFolders[0].uri.fsPath;
      }
      if (!targetDir) {
        vscode.window.showWarningMessage("Open a Faro file or workspace folder to run tests.");
        return;
      }
      runInFaroTerminal(`${quoteShellArg(serverPath)} test ${quoteShellArg(targetDir)}`);
    }),
    vscode.commands.registerCommand("faro.verifyFile", () => {
      const editor = vscode.window.activeTextEditor;
      if (!editor || editor.document.uri.scheme !== "file") {
        vscode.window.showWarningMessage("Open a saved .faro file to verify.");
        return;
      }
      runInFaroTerminal(`${quoteShellArg(serverPath)} verify ${quoteShellArg(editor.document.uri.fsPath)}`);
    })
  );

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
          const kind =
            a.kind === "source.format"
              ? vscode.CodeActionKind.Source.append("format")
              : vscode.CodeActionKind.QuickFix;
          const action = new vscode.CodeAction(a.title, kind);
          action.isPreferred = Boolean(a.isPreferred);
          const wsEdit = toVscodeWorkspaceEdit(a.edit);
          if (wsEdit) {
            action.edit = wsEdit;
          }
          return action;
        });
      },
    }),
    vscode.languages.registerDocumentSymbolProvider("faro", {
      async provideDocumentSymbols(doc) {
        const symbols = await client.request("textDocument/documentSymbol", {
          textDocument: { uri: doc.uri.toString() },
        });
        return (symbols || []).map(
          (s) =>
            new vscode.DocumentSymbol(
              s.name,
              s.detail || "",
              toVscodeSymbolKind(s.kind),
              toVscodeRange(s.range),
              toVscodeRange(s.selectionRange || s.range)
            )
        );
      },
    }),
    vscode.languages.registerReferenceProvider("faro", {
      async provideReferences(doc, position, ctx) {
        const locs = await client.request("textDocument/references", {
          textDocument: { uri: doc.uri.toString() },
          position: toLspPos(position),
          context: { includeDeclaration: Boolean(ctx && ctx.includeDeclaration) },
        });
        return (locs || []).map((l) => new vscode.Location(vscode.Uri.parse(l.uri), toVscodeRange(l.range)));
      },
    }),
    vscode.languages.registerRenameProvider("faro", {
      async provideRenameEdits(doc, position, newName) {
        const edit = await client.request("textDocument/rename", {
          textDocument: { uri: doc.uri.toString() },
          position: toLspPos(position),
          newName,
        });
        return toVscodeWorkspaceEdit(edit);
      },
    }),
    vscode.languages.registerCompletionItemProvider(
      "faro",
      {
        async provideCompletionItems(doc, position) {
          const items = await client.request("textDocument/completion", {
            textDocument: { uri: doc.uri.toString() },
            position: toLspPos(position),
          });
          return (items || []).map((it) => new vscode.CompletionItem(it.label, toVscodeCompletionKind(it.kind)));
        },
      },
      "."
    ),
    vscode.languages.registerWorkspaceSymbolProvider({
      async provideWorkspaceSymbols(query) {
        const symbols = await client.request("workspace/symbol", { query });
        return (symbols || []).map(
          (s) =>
            new vscode.SymbolInformation(
              s.name,
              toVscodeSymbolKind(s.kind),
              "",
              new vscode.Location(vscode.Uri.parse(s.location.uri), toVscodeRange(s.location.range))
            )
        );
      },
    }),
    vscode.languages.registerSignatureHelpProvider(
      "faro",
      {
        async provideSignatureHelp(doc, position) {
          const res = await client.request("textDocument/signatureHelp", {
            textDocument: { uri: doc.uri.toString() },
            position: toLspPos(position),
          });
          if (!res) return null;
          const help = new vscode.SignatureHelp();
          help.signatures = res.signatures.map((s) => {
            const sig = new vscode.SignatureInformation(s.label);
            sig.parameters = s.parameters.map((p) => new vscode.ParameterInformation(p.label));
            return sig;
          });
          help.activeSignature = res.activeSignature;
          help.activeParameter = res.activeParameter;
          return help;
        },
      },
      "(",
      ","
    ),
    vscode.languages.registerDocumentSemanticTokensProvider(
      "faro",
      {
        async provideDocumentSemanticTokens(doc) {
          const res = await client.request("textDocument/semanticTokens/full", {
            textDocument: { uri: doc.uri.toString() },
          });
          return res && new vscode.SemanticTokens(new Uint32Array(res.data));
        },
      },
      new vscode.SemanticTokensLegend(client.tokenTypes)
    ),
    vscode.languages.registerInlayHintsProvider("faro", {
      async provideInlayHints(doc, range) {
        const hints = await client.request("textDocument/inlayHint", {
          textDocument: { uri: doc.uri.toString() },
          range: toLspRange(range),
        });
        return (hints || []).map((h) => {
          const ih = new vscode.InlayHint(
            new vscode.Position(h.position.line, h.position.character),
            h.label,
            vscode.InlayHintKind.Type
          );
          ih.paddingLeft = Boolean(h.paddingLeft);
          return ih;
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
