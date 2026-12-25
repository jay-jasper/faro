// The compiler and the programs it makes, for the playground's worker and for tools/site/test.mjs.
const HEAP_START = 64 << 20; // as in play.c
const text = new TextDecoder();

class Exit extends Error {
    constructor(code) {
        super(`exit ${code}`);
        this.code = code;
    }
}

// Like %.<digits>g of C.
function general(value, digits) {
    if (Number.isNaN(value)) return "nan";
    if (!Number.isFinite(value)) return value < 0 ? "-inf" : "inf";
    if (value === 0) return Object.is(value, -0) ? "-0" : "0";
    const exp = Number(value.toExponential(digits - 1).split("e")[1]);
    if (exp < -4 || exp >= digits) {
        const [m, e] = value.toExponential(digits - 1).split("e");
        const short = m.includes(".") ? m.replace(/\.?0+$/, "") : m;
        return `${short}e${e[0]}${e.slice(1).padStart(2, "0")}`;
    }
    const s = value.toFixed(digits - 1 - exp);
    return s.includes(".") ? s.replace(/\.?0+$/, "") : s;
}

// Starts the compiler: a function that takes what to do ("run", "c" or "format") and the program.
export async function loadCompiler(module) {
    let memory, table, sp, call, said;
    // After a trap the memory of the compiler may be in any state: the next call gets a new one.
    async function start() {
        memory = new WebAssembly.Memory({ initial: (HEAP_START >> 16) + 256 });
        sp = new WebAssembly.Global({ value: "i32", mutable: true }, HEAP_START);
        // The object asks for the table size it needs.
        const env = {
            __linear_memory: memory,
            __stack_pointer: sp,
            host_write: (_, at, n) => { said += text.decode(new Uint8Array(memory.buffer, at, n)); },
            host_exit: (code) => { throw new Exit(code); },
            host_read: (at, n) => Number(text.decode(new Uint8Array(memory.buffer, at, n))),
            host_number: (at, value, digits) => new TextEncoder().encodeInto(general(value, digits), new Uint8Array(memory.buffer, at, 40)).written,
        };
        for (let size = 1024; ; size *= 2) {
            table = new WebAssembly.Table({ element: "anyfunc", initial: size });
            env.__indirect_function_table = table;
            try {
                call = (await WebAssembly.instantiate(module, { env })).exports;
                return;
            } catch (e) {
                if (size > 1 << 20) throw e;
            }
        }
    }
    await start();
    return async (what, source) => {
        const a = new TextEncoder().encode(what);
        const b = new TextEncoder().encode(source);
        said = "";
        try {
            const at = call.play_room(a.length + b.length);
            new Uint8Array(memory.buffer).set(a, at);
            new Uint8Array(memory.buffer).set(b, at + a.length);
            const out = new Uint32Array(memory.buffer, call.play_text(at, a.length, at + a.length, b.length), 2);
            return new Uint8Array(memory.buffer.slice(out[0], out[0] + out[1]));
        } catch (e) {
            await start();
            const why = e instanceof RangeError ? "this program is nested too deep for the browser" : said || String(e);
            return new TextEncoder().encode(`error\n1\t1\t${why.trim()}\n`);
        }
    };
}

// Gives the memory of a module at most 256 MB. Its memory section holds one memory without a limit.
function limitMemory(bytes) {
    const number = (at) => {
        let value = 0, shift = 0, byte;
        do {
            byte = bytes[at++];
            value += (byte & 127) * 2 ** shift;
            shift += 7;
        } while (byte > 127);
        return [value, at];
    };
    for (let at = 8; at < bytes.length;) {
        const [size, body] = number(at + 1);
        if (bytes[at] === 5) {
            if (bytes[body] !== 1 || bytes[body + 1] !== 0) throw new Error("a memory of another kind");
            const pages = bytes.slice(body + 2, body + size);
            const section = [5, size + 2, 1, 1, ...pages, 0x80, 0x20];
            const out = new Uint8Array(bytes.length + 2);
            out.set(bytes.subarray(0, at));
            out.set(section, at);
            out.set(bytes.subarray(body + size), at + section.length);
            return out;
        }
        at = body + size;
    }
    return bytes;
}

// A program says itself why it stops, except when it gets no more memory.
function why(e) {
    if (e instanceof RangeError) return "the program ran out of stack";
    return e instanceof WebAssembly.RuntimeError && e.message.includes("unreachable") ? "the program ran out of memory" : e.message;
}

// Runs a program for WASI. `write(fd, bytes)` gets what it prints. Returns the exit code.
export async function runProgram(bytes, write) {
    let memory;
    const view = () => new DataView(memory.buffer);
    const wasi = {
        fd_write(fd, vecs, count, written) {
            let n = 0;
            for (let i = 0; i < count; i++) {
                const at = view().getUint32(vecs + 8 * i, true);
                const len = view().getUint32(vecs + 8 * i + 4, true);
                write(fd, new Uint8Array(memory.buffer.slice(at, at + len)));
                n += len;
            }
            view().setUint32(written, n, true);
            return 0;
        },
        proc_exit(code) { throw new Exit(code); },
        clock_time_get(clock, _, at) {
            view().setBigUint64(at, BigInt(Math.round((clock === 0 ? Date.now() : performance.now()) * 1e6)), true);
            return 0;
        },
        random_get(at, len) {
            for (let i = 0; i < len; i += 65536) {
                crypto.getRandomValues(new Uint8Array(memory.buffer, at + i, Math.min(len - i, 65536)));
            }
            return 0;
        },
        // `Clock.sleep_ms` asks for one time. This runs in a worker, which nothing else waits for.
        poll_oneoff(asked, _, count, done) {
            const end = performance.now() + Number(view().getBigUint64(asked + 24, true)) / 1e6;
            while (performance.now() < end);
            view().setUint32(done, count, true);
            return 0;
        },
    };
    // Here are no files, no arguments and no input: the rest answers 8, "no such descriptor".
    const host = new Proxy(wasi, { get: (has, name) => has[name] ?? (() => 8) });
    const { instance } = await WebAssembly.instantiate(limitMemory(bytes), { wasi_snapshot_preview1: host });
    memory = instance.exports.memory;
    try {
        instance.exports._start();
        return 0;
    } catch (e) {
        if (e instanceof Exit) return e.code;
        write(2, new TextEncoder().encode(`\n${why(e)}\n`));
        return 101;
    }
}
