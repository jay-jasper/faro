// For the pages of the documentation: colours, and which part is on the screen.
import { highlight } from "./highlight.js";

for (const code of document.querySelectorAll("code.faro")) highlight(code, code.textContent);

const links = [...document.querySelectorAll(".contents a")].map((a) => [a, document.getElementById(a.hash.slice(1))]);
let current;

// The last heading in the upper third of the screen or above it says where the reader is.
function follow() {
    const next = links.findLast(([, heading]) => heading.getBoundingClientRect().top < innerHeight / 3)?.[0];
    if (next === current) return;
    current?.removeAttribute("aria-current");
    next?.setAttribute("aria-current", "true");
    current = next;
    const list = next?.closest(".contents");
    if (list && list.scrollHeight > list.clientHeight) list.scrollTop = next.offsetTop - list.clientHeight / 2;
}
let isWaiting = false;
addEventListener("scroll", () => {
    if (isWaiting) return;
    isWaiting = true;
    requestAnimationFrame(() => { isWaiting = false; follow(); });
}, { passive: true });
follow();
