// Runs the programs of a Markdown file with the compiler of the playground and compares what they
// print with the block of text below them. usage: node test.mjs play.wasm file.md...
import { readFile } from "node:fs/promises";
import { loadCompiler, runProgram } from "./faro.js";

const [wasm, ...files] = process.argv.slice(2);
const compile = await loadCompiler(await WebAssembly.compile(await readFile(wasm)));
const text = new TextDecoder();
let checked = 0, wrong = 0;

async function result(source) {
    const out = await compile("run", source);
    if (out[0] !== 0) return text.decode(out);
    let printed = "";
    const code = await runProgram(out, (fd, bytes) => { if (fd === 1) printed += text.decode(bytes); });
    return code === 0 ? printed : `${printed}trap\n`;
}

for (const file of files) {
    const source = await readFile(file, "utf8");
    for (const [, program, want] of source.matchAll(/^```faro\n(.*?)^```\n\n```text\n(.*?)^```$/gms)) {
        const got = await result(program);
        checked++;
        // An error is named by its code alone.
        if (want.startsWith("E_") ? got.startsWith("error") && got.includes(want.trim()) : got === want) continue;
        wrong++;
        console.log(`${file}: this program\n${program}\nprinted\n${got}\ninstead of\n${want}`);
    }
}
console.log(`playground: ${checked} programs, ${wrong} wrong`);
process.exit(wrong || !checked ? 1 : 0);
