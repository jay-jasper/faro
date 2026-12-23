// Colours Faro code. What a function may do and what it promises get a colour of their own.
const TOKEN = /(\/\/.*)|("(?:[^"\\\n]|\\.)*"?|'(?:[^'\\\n]|\\.)')|(\buses\s*\[[^\]\n]*\]|\b(?:contract|require|ensure|invariant|decreases|onfail|old)\b)|\b(as|await|break|cap|comptime|const|continue|defer|else|enum|extern|false|fn|for|if|impl|in|inout|let|match|mod|mut|pub|return|self|static|struct|take|trait|true|unique|unsafe|use|while|with)\b|(@\w+)|\b(\d\w*(?:\.\d\w*)?)|\b([A-Z]\w*|[iuf](?:8|16|32|64)|usize|isize|bool|str|char)\b/g;
const KINDS = ["comment", "string", "promise", "keyword", "comment", "number", "type"];

export function highlight(element, source) {
    const parts = [];
    let from = 0;
    for (const found of source.matchAll(TOKEN)) {
        if (found.index > from) parts.push(source.slice(from, found.index));
        const span = document.createElement("span");
        span.className = KINDS[found.slice(1).findIndex((group) => group !== undefined)];
        span.textContent = found[0];
        parts.push(span);
        from = found.index + found[0].length;
    }
    parts.push(source.slice(from));
    element.replaceChildren(...parts);
}
