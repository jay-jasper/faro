// Compiles and runs programs away from the page, which can stop it at any time.
import { loadCompiler, runProgram } from "./faro.js";

const LIMIT = 256 << 10;
const text = new TextDecoder();
const compiler = WebAssembly.compileStreaming(fetch("play.wasm")).then(loadCompiler);
compiler.then(() => postMessage({ kind: "ready" }), (e) => postMessage({ kind: "broken", text: e.message }));

onmessage = async ({ data: { what, source } }) => {
    const compile = await compiler;
    const start = performance.now();
    const out = await compile(what, source);
    const compiled = performance.now();
    if (out[0] !== 0) {
        const answer = text.decode(out);
        const end = answer.indexOf("\n");
        postMessage({ kind: answer.slice(0, end), text: answer.slice(end + 1) });
        return;
    }
    let parts = [], waiting = 0, size = 0, sent = compiled;
    const flush = () => {
        if (parts.length) postMessage({ kind: "print", parts });
        parts = [];
        waiting = 0;
        sent = performance.now();
    };
    let isFull = false;
    const code = await runProgram(out, (fd, bytes) => {
        size += bytes.length;
        if (size > LIMIT && !isFull) {
            isFull = true;
            throw new Error("stopped after 256 KB of output");
        }
        parts.push([fd, bytes]);
        waiting += bytes.length;
        if (waiting > 8192 || performance.now() - sent > 50) flush();
    });
    flush();
    postMessage({ kind: "done", code, compile: compiled - start, run: performance.now() - compiled });
};
