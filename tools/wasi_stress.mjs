// Runs a WASI program as examples/wasi_text/run.mjs does, but memory is collected all the time and
// what is freed is overwritten: node wasi_stress.mjs app.wasm arguments...
// FARO_STRESS is how many blocks may be taken between two collections; with 0 it is as always.
// FARO_MIB is how much memory the program may have in the end.
import { readFileSync } from "node:fs";
import { WASI } from "node:wasi";

const wasi = new WASI({ version: "preview1", args: process.argv.slice(2), env: process.env, preopens: { ".": "." } });
const { instance } = await WebAssembly.instantiate(readFileSync(process.argv[2]), wasi.getImportObject());
// See `lw_heap` in lower.faro.
new DataView(instance.exports.memory.buffer).setBigUint64(848, BigInt(process.env.FARO_STRESS ?? 1), true);
process.exitCode = wasi.start(instance);
const mib = instance.exports.memory.buffer.byteLength / 1048576;
if (mib > Number(process.env.FARO_MIB ?? 4096)) {
    console.error(`the program has ${mib} MiB`);
    process.exitCode = 1;
}
