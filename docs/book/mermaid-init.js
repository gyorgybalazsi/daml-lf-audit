// Draws the book's ```mermaid blocks (the diagrams chapter, issue #41).
// mdBook leaves them as <code class="language-mermaid">; this swaps each for
// the <pre class="mermaid"> Mermaid looks for, then loads Mermaid as an ES
// module from jsDelivr. Without the network the blocks stay readable text.
(function () {
  const blocks = document.querySelectorAll("code.language-mermaid");
  if (blocks.length === 0) return;
  for (const code of blocks) {
    const pre = document.createElement("pre");
    pre.className = "mermaid";
    pre.textContent = code.textContent;
    code.parentElement.replaceWith(pre);
  }
  const dark = ["coal", "navy", "ayu"].some((t) => document.documentElement.classList.contains(t));
  import("https://cdn.jsdelivr.net/npm/mermaid@11/dist/mermaid.esm.min.mjs").then(({ default: mermaid }) => {
    mermaid.initialize({ startOnLoad: false, theme: dark ? "dark" : "default" });
    mermaid.run({ querySelector: "pre.mermaid" });
  });
})();
