#!/usr/bin/env python3
"""Builds the site: the documentation and a playground that runs in the browser alone.

usage: build.py [--out DIR] [--faroc PATH] [--wasm-only]

The playground is the compiler itself, compiled to one WebAssembly module by a clang that knows
wasm32 (set WASM_CC to choose one). No other tool or library is needed.
"""
import argparse, html, os, re, shutil, subprocess, sys
from pathlib import Path
from urllib.parse import quote

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
PACKAGES = {
    "cli": "Options and arguments of a command", "collections": "Deques, ordered maps, sets and sorting",
    "compress": "LZ77 compression and Adler-32", "core": "Integer maths, ASCII and search, without a heap",
    "crypto": "Hashes, authenticated encryption, signatures and key exchange", "csv": "Tables as RFC 4180 text",
    "db": "A small document store in a file", "fs": "Files and folders",
    "http": "HTTP clients and servers, URLs and routes", "jwt": "Signed tokens with HS256",
    "kv": "A key-value store that survives a crash", "log": "Levels and structured lines",
    "net": "TCP connections and pools of them", "path": "Taking paths apart and putting them together",
    "regex": "Regular expressions that take linear time", "sync": "Counters, locks and channels between threads",
    "testing": "Assertions and property tests", "text": "Searching, splitting, Base64, hex and JSON",
    "time": "Clocks and dates", "tls": "HTTPS requests and certificates", "toml": "Reading and writing TOML",
    "ui": "Views for the terminal and for HTML", "uuid": "Random identifiers",
}


def run(*args, **kw):
    done = subprocess.run([str(a) for a in args], cwd=ROOT, text=True, **kw)
    if done.returncode:
        sys.exit(f"build.py: {args[0]} failed")
    return done


def clang(is_needed):
    for cc in filter(None, [os.environ.get("WASM_CC"), "clang", "/opt/homebrew/opt/llvm/bin/clang", "/usr/local/opt/llvm/bin/clang"]):
        if shutil.which(cc) and "wasm32" in subprocess.run([cc, "--print-targets"], capture_output=True, text=True).stdout:
            return cc
    print("build.py: no clang for wasm32 found, so no playground; set WASM_CC to one (the clang of Xcode is not)")
    sys.exit(1 if is_needed else 0)


def playground(out, faroc, is_needed):
    cc = clang(is_needed)
    made = ROOT / "build" / "play"
    made.mkdir(parents=True, exist_ok=True)
    run(faroc, "emit-c", "-o", made / "play.c", *[p for p in sorted((ROOT / "compiler/faroc/src").glob("*.faro")) if p.name != "main.faro"], HERE / "play.faro")
    run(cc, "--target=wasm32", "-std=c11", "-Os", "-mbulk-memory", "-Wall", "-Wextra", "-Werror", f"-I{HERE / 'libc'}", "-Iruntime",
        f'-DPLAY_GEN="{made / "play.c"}"', "-c", HERE / "play.c", "-o", made / "play.o")
    run(sys.executable, HERE / "wasm_link.py", made / "play.o", out / "play.wasm", "play_room", "play_text")


def slug(text):
    return re.sub(r"[^\w\- ]", "", re.sub(r"<[^>]*>", "", text).lower()).strip().replace(" ", "-")


class Page:
    """A Markdown text as HTML: what the documents of this repository use of it, and no more."""

    def __init__(self, text, can_play=False):
        self.lines, self.at, self.can_play = text.split("\n"), 0, can_play
        self.title, self.contents, self.ids = "", [], set()
        self.body = self.blocks(0)

    def link(self, m):
        text, to = m.group(1), m.group(2)
        page, _, part = to.partition("#")
        if to.startswith("https://") or not page:
            return f'<a href="{to}">{text}</a>'
        known = {"guide.md": "guide.html", "tutorial.md": "tutorial.html", "upgrade-2.0.md": "upgrade-2.0.html", "std-api.md": "std.html", "../std/README.md": "std.html",
                 "../tools/site/README.md": "index.html"}
        if page in known:
            return f'<a href="{known[page]}{"#" + part if part else ""}">{text}</a>'
        # A file of the repository, which the site does not have.
        return text if text.startswith("<code>") else f"<code>{text}</code>"

    def inline(self, text):
        parts = re.split(r"(`[^`]+`)", text)
        kept = [f"<code>{html.escape(p[1:-1], False)}</code>" if p.startswith("`") and len(p) > 1 else html.escape(p, False).replace("&lt;br&gt;", "<br>") for p in parts]
        text = "".join(kept)
        text = re.sub(r"\[((?:[^\[\]]|\[[^\]]*\])+)\]\(([^)\s]+)\)", self.link, text)
        return re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", text)

    def heading(self, level, text):
        said = self.inline(text)
        name = re.match(r"`pub \w+ (\w+)", text)
        short = f"<code>{name.group(1)}</code>" if name else said
        anchor = base = name.group(1) if name else slug(text.replace("`", ""))
        n = 1
        while anchor in self.ids:
            anchor, n = f"{base}-{n}", n + 1
        self.ids.add(anchor)
        if level == 1 and not self.title:
            self.title = html.unescape(re.sub(r"<[^>]*>", "", said))
            return f"<h1>{said}</h1>"
        if level <= 3:
            self.contents.append((level, anchor, short))
        return f'<h{level} id="{anchor}" tabindex="-1">{said}</h{level}>'

    def fence(self, indent):
        kind = self.lines[self.at].strip()[3:]
        self.at += 1
        code = []
        while not self.lines[self.at].strip().startswith("```"):
            code.append(self.lines[self.at][indent:])
            self.at += 1
        self.at += 1
        text = "\n".join(code)
        block = f'<pre tabindex="0"><code class="{kind or "text"}">{html.escape(text, False)}</code></pre>'
        if self.can_play and kind == "faro" and "fn main()" in text:
            block = f'<div class="program">{block}<a href="index.html#{quote(text + chr(10), safe="")}">Open in the playground</a></div>'
        elif self.can_play and kind == "text":
            block = block.replace("<pre", '<pre class="printed"')
        return block

    def table(self):
        rows = []
        while self.at < len(self.lines) and self.lines[self.at].startswith("|"):
            rows.append([c.strip().replace("\\|", "|") for c in re.split(r"(?<!\\)\|", self.lines[self.at])[1:-1]])
            self.at += 1
        head = "".join(f'<th scope="col">{self.inline(c)}</th>' for c in rows[0])
        body = "".join("<tr>" + "".join(f"<td>{self.inline(c)}</td>" for c in row) + "</tr>" for row in rows[2:])
        return f'<div class="wide" tabindex="0"><table><thead><tr>{head}</tr></thead><tbody>{body}</tbody></table></div>'

    def list(self, indent):
        mark = re.compile(r"( *)([-*]|\d+\.) +(.*)")
        first = mark.match(self.lines[self.at])
        tag = "ul" if first.group(2) in "-*" else "ol"
        items = []
        while self.at < len(self.lines):
            m = mark.match(self.lines[self.at])
            if not m or len(m.group(1)) != indent:
                break
            self.at += 1
            text = [m.group(3)]
            while self.at < len(self.lines) and re.match(r" +\S", self.lines[self.at]) and not mark.match(self.lines[self.at]) and not self.lines[self.at].strip().startswith("```"):
                text.append(self.lines[self.at].strip())
                self.at += 1
            items.append(f"<li>{self.inline(' '.join(text))}{self.blocks(indent + 1)}</li>")
        return f"<{tag}>{''.join(items)}</{tag}>"

    def blocks(self, least):
        """The blocks from here on that stand at least `least` columns to the right."""
        out = []
        while self.at < len(self.lines):
            line = self.lines[self.at]
            indent = len(line) - len(line.lstrip())
            if not line.strip():
                after = next((l for l in self.lines[self.at:] if l.strip()), None)
                if after is None or len(after) - len(after.lstrip()) < least:
                    if least:
                        break
                self.at += 1
            elif indent < least:
                break
            elif line.strip().startswith("```"):
                out.append(self.fence(indent))
            elif m := re.match(r"(#{1,6}) (.*)", line):
                self.at += 1
                out.append(self.heading(len(m.group(1)), m.group(2)))
            elif line.startswith("|"):
                out.append(self.table())
            elif re.fullmatch(r"-{3,}", line):
                self.at += 1
            elif re.match(r" *([-*]|\d+\.) ", line):
                out.append(self.list(indent))
            else:
                text = []
                while self.at < len(self.lines) and self.lines[self.at].strip() and not re.match(r" *(```|#{1,6} |\||[-*] |\d+\. )", self.lines[self.at]):
                    text.append(self.lines[self.at].strip())
                    self.at += 1
                if not text:  # looks like a block, but is none
                    text.append(self.lines[self.at].strip())
                    self.at += 1
                out.append(f"<p>{self.inline(' '.join(text))}</p>")
        return "\n".join(out)


def write(out, name, title, main, here, script):
    links = [("index.html", "Playground"), ("tutorial.html", "Tutorial"), ("guide.html", "Guide"), ("std.html", "Standard library")]
    nav = "".join(f'<li><a href="{to}"{" aria-current=\"page\"" if to == here else ""}>{text}</a></li>' for to, text in links)
    page = (HERE / "page.html").read_text()
    for key, value in {"TITLE": html.escape(title), "NAV": nav, "MAIN": main, "SCRIPT": script}.items():
        page = page.replace("{{" + key + "}}", value)
    (out / name).write_text(page)


def document(out, name, page, here, before=""):
    contents = "".join(f'<li class="level{level}"><a href="#{anchor}">{text}</a></li>' for level, anchor, text in page.contents)
    main = (f'<main id="content" class="document"><nav class="contents" aria-label="On this page"><details open><summary>On this page</summary><ul>{contents}</ul></details></nav>'
            f"<article>{before}{page.body}</article></main>")
    write(out, name, f"{page.title} | Faro", main, here, "page.js")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", type=Path, default=ROOT / "build" / "site")
    ap.add_argument("--faroc", default=ROOT / "build" / "faroc")
    ap.add_argument("--wasm-only", action="store_true", help="only the compiler of the playground, and nothing without a clang for it")
    a = ap.parse_args()
    out = a.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    playground(out, a.faroc, not a.wasm_only)
    if a.wasm_only:
        return

    for name in ["style.css", "icon.svg", "faro.js", "worker.js", "play.js", "page.js", "highlight.js"]:
        shutil.copy(HERE / name, out / name)

    tutorial = (ROOT / "docs" / "tutorial.md").read_text()
    examples = [("A ship on its way in", (HERE / "harbour.faro").read_text())]
    for part in tutorial.split("\n## ")[1:]:
        first = re.search(r"```faro\n(.*?)```", part, re.S)
        if first:
            examples.append((part.split("\n")[0], first.group(1)))
    options = "".join(f'<option value="{html.escape(code)}">{html.escape(title)}</option>' for title, code in examples)
    home = (HERE / "index.html").read_text().replace("{{EXAMPLES}}", options).replace("{{FIRST}}", html.escape(examples[0][1], False))
    write(out, "index.html", "Faro, a language whose functions say what they do", home, "index.html", "play.js")

    document(out, "tutorial.html", Page(tutorial, can_play=True), "tutorial.html")
    document(out, "upgrade-2.0.html", Page((ROOT / "docs" / "upgrade-2.0.md").read_text(), can_play=True), "guide.html")
    document(out, "guide.html", Page((ROOT / "docs" / "guide.md").read_text()), "guide.html")

    names = sorted(p.parent.name for p in (ROOT / "std").glob("*/faro.toml"))
    if names != sorted(PACKAGES):
        sys.exit(f"build.py: PACKAGES does not list what std/ has: {set(names) ^ set(PACKAGES)}")
    rows = []
    for name in names:
        text = run(a.faroc, "doc", f"std/{name}", capture_output=True).stdout
        page = Page(re.sub(r"^# .*", f"# std/{name}", text))
        document(out, f"std-{name}.html", page, "std.html", f'<p><a href="std.html">Standard library</a></p>')
        rows.append(f'<li><a href="std-{name}.html"><code>std/{name}</code></a> {html.escape(PACKAGES[name])}</li>')
    write(out, "std.html", "Standard library | Faro",
          f'<main id="content" class="plain"><h1>Standard library</h1><p>{len(names)} packages, all written in Faro. '
          "Each page lists what a package offers, and what each function uses.</p>"
          f'<ul class="packages">{"".join(rows)}</ul></main>', "std.html", "page.js")
    print(f"build.py: {len(list(out.glob('*.html')))} pages in {out}")


main()
