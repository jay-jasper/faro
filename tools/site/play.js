import { highlight } from "./highlight.js";

const TIME_LIMIT = 10_000;
const $ = (id) => document.getElementById(id);
const source = $("source"), shown = $("shown"), out = $("out"), status = $("status"), problems = $("problems");
let worker, timer, isReady = false;

function show() {
    // A last line that is empty has no height of its own.
    highlight(shown, `${source.value}\n`);
}

function setText(text) {
    source.focus();
    source.select();
    // Unlike `value = ...`, this can be undone.
    if (!document.execCommand("insertText", false, text)) source.value = text;
    source.setSelectionRange(0, 0);
    source.scrollTop = 0;
    show();
}

function busy(is) {
    for (const id of ["run", "format", "emit"]) $(id).disabled = is;
    $("stop").hidden = !is;
    clearTimeout(timer);
}

function start() {
    isReady = false;
    worker = new Worker("worker.js", { type: "module" });
    worker.onmessage = ({ data }) => answer[data.kind](data);
    worker.onerror = () => answer.broken({ text: "it did not load" });
}

function stop(why) {
    worker.terminate();
    busy(false);
    status.textContent = why;
    start();
}

function ask(what) {
    out.replaceChildren();
    problems.replaceChildren();
    status.textContent = isReady ? "Working" : "Loading the compiler (1.4 MB)";
    busy(true);
    if (isReady) limit();
    worker.postMessage({ what, source: source.value });
}

function limit() {
    timer = setTimeout(() => stop("Stopped after 10 seconds"), TIME_LIMIT);
}

function goTo(line, col) {
    const before = source.value.split("\n").slice(0, line - 1).join("\n").length + (line > 1 ? 1 : 0);
    source.focus();
    source.setSelectionRange(before + col - 1, before + col);
}

const text = new TextDecoder();
const answer = {
    ready() {
        isReady = true;
        if (!$("stop").hidden) limit();
    },
    broken({ text }) {
        busy(false);
        status.textContent = `The compiler cannot run in this browser: ${text}`;
    },
    print({ parts }) {
        for (const [fd, bytes] of parts) {
            const part = document.createElement("span");
            if (fd === 2) part.className = "stderr";
            part.textContent = text.decode(bytes);
            out.append(part);
        }
    },
    done({ code, compile, run }) {
        busy(false);
        const times = `compiled in ${compile.toFixed(0)} ms, ran for ${run.toFixed(0)} ms`;
        status.textContent = code === 0 ? `Finished: ${times}` : `Ended with exit code ${code}: ${times}`;
    },
    text({ text }) {
        busy(false);
        if (asked === "format") {
            if (text !== source.value) setText(text);
            status.textContent = "Formatted";
        } else {
            out.textContent = text;
            status.textContent = "This is the C11 that faroc makes of it";
        }
    },
    note({ text }) {
        busy(false);
        out.textContent = text;
        status.textContent = "The program is right, but the browser cannot run it";
    },
    error({ text }) {
        busy(false);
        const found = text.trimEnd().split("\n").map((row) => row.split("\t"));
        status.textContent = found.length === 1 ? "The compiler found an error" : `The compiler found ${found.length} errors`;
        for (const [line, col, ...message] of found) {
            const go = document.createElement("button");
            go.type = "button";
            go.textContent = `Line ${line}`;
            go.addEventListener("click", () => goTo(+line, +col));
            const row = document.createElement("li");
            row.append(go, ` ${message.join(" ").replace(/^line \d+:\d+: /, "")}`);
            problems.append(row);
        }
    },
};

let asked = "";
for (const [id, what] of [["run", "run"], ["format", "format"], ["emit", "c"]]) {
    $(id).addEventListener("click", () => ask(asked = what));
}
$("stop").addEventListener("click", () => stop("Stopped"));
$("share").addEventListener("click", async () => {
    history.replaceState(null, "", `#${encodeURIComponent(source.value)}`);
    status.textContent = "The link in the address bar holds the program now";
    await navigator.clipboard?.writeText(location.href);
    status.textContent = "Copied a link that holds the program";
});
$("example").addEventListener("change", ({ target }) => {
    setText(target.value);
    out.replaceChildren();
    problems.replaceChildren();
    status.textContent = "";
});
source.addEventListener("input", show);
source.addEventListener("scroll", () => {
    shown.parentElement.scrollTop = source.scrollTop;
    shown.parentElement.scrollLeft = source.scrollLeft;
});
source.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        if (!$("run").disabled) ask(asked = "run");
    } else if (e.key === "Enter" && !e.isComposing) {
        const before = source.value.slice(0, source.selectionStart).split("\n").pop();
        const indent = before.match(/^ */)[0] + (/[{[(]\s*$/.test(before) ? "    " : "");
        if (indent && document.execCommand("insertText", false, `\n${indent}`)) e.preventDefault();
    }
});

function fromLink() {
    if (location.hash.length < 2) return;
    try {
        source.value = decodeURIComponent(location.hash.slice(1));
        $("example").selectedIndex = -1;
    } catch {
        status.textContent = "The link to this program is damaged";
    }
}
addEventListener("hashchange", () => { fromLink(); show(); });
fromLink();
show();
start();
