import assert from "node:assert/strict";
import { test } from "node:test";
import { h } from "preact";
import render from "preact-render-to-string";
import { markdown } from "../src/markdown.ts";

const html = (source: string) => render(h("div", null, markdown(source))).slice(5, -6);

test("ordinary markdown", () => {
  assert.equal(html("# Title\n\nSome **bold** and `code <b>`."), "<h3>Title</h3><p>Some <strong>bold</strong> and <code>code &lt;b></code>.</p>");
  assert.equal(html("- one\n- two"), "<ul><li>one</li><li>two</li></ul>");
  assert.match(html("| a | b |\n|---|---|\n| 1 | 2 |"), /<th>a<\/th><th>b<\/th>.*<td>1<\/td><td>2<\/td>/);
  assert.match(html("```html\n<script>x</script>\n```"), /<pre tabindex="0"><code>&lt;script>x&lt;\/script><\/code><\/pre>/);
  assert.equal(html("Tom &amp; Jerry &lt;3"), "<p>Tom &amp; Jerry &lt;3</p>");
});

test("links open safely, and only the web's", () => {
  assert.equal(html("[x](https://a.example/?a=1)"), '<p><a href="https://a.example/?a=1" target="_blank" rel="noopener noreferrer nofollow">x</a></p>');
  assert.match(html("<https://a.example/x>"), /href="https:\/\/a\.example\/x"/);
  for (const bad of ["javascript:alert(1)", "JaVaScRiPt:alert(1)", "data:text/html,x", "vbscript:x", "/api/auth/logout", "&#106;avascript:alert(1)", "java&#x0A;script:alert(1)"]) {
    assert.doesNotMatch(html(`[x](<${bad}>)`), /<a/, bad);
    assert.doesNotMatch(html(`<a href="${bad}">x</a>`), /<a/, bad);
  }
});

test("images come from Modrinth through the daemon, or not at all", () => {
  assert.equal(html("![pic](https://cdn.modrinth.com/a.png)"), '<p><img src="/api/modrinth/icon?url=https%3A%2F%2Fcdn.modrinth.com%2Fa.png" alt="pic" loading="lazy"/></p>');
  assert.match(html('<center><img width=9 src="https://cdn.modrinth.com/a.png" alt="b"></center>'), /<img src="\/api\/modrinth\/icon/);
  for (const bad of ["https://evil.example/t.png", "https://cdn.modrinth.com.evil.example/t.png", "http://cdn.modrinth.com/a.png", "//evil.example/x", "data:image/svg+xml,x"]) {
    assert.doesNotMatch(html(`![x](${bad})`), /<img|evil/, bad);
    assert.doesNotMatch(html(`<img src="${bad}">`), /<img|evil/, bad);
  }
});

test("HTML never becomes HTML", () => {
  const attacks = [
    "<script>alert(1)</script>",
    "<img src=x onerror=alert(1)>",
    "<svg onload=alert(1)>",
    "<iframe src=https://evil.example></iframe>",
    "<scr<script>ipt>alert(1)</script>",
    "<style>body{display:none}</style>",
    "text <b onclick=alert(1)>bold</b>",
    "<details open ontoggle=alert(1)>x</details>",
    '<a href="https://ok.example" onmouseover="alert(1)">x</a>',
    "<!-- <script>alert(1)</script>",
    "[x](https://a.example\" onclick=\"alert(1))",
    "- <form action=/api/auth/logout method=post><button>x</button></form>",
    "<img alt='](x) <script>alert(1)</script>' src=https://cdn.modrinth.com/a>",
  ];
  const allowed = /^<\/?(p|strong|em|del|code|pre|ul|ol|li|h[3-6]|a|img|br|hr|blockquote|div|table|thead|tbody|tr|th|td)\b/;
  for (const attack of attacks) {
    const out = html(attack);
    for (const tag of out.match(/<[^>]*>/g) ?? []) {
      assert.match(tag, allowed, `${attack} gave ${out}`);
      assert.doesNotMatch(tag, /\son\w+=|style=/i, `${attack} gave ${out}`);
    }
  }
});

test("text inside HTML is kept", () => {
  const out = html('<div align="center">\n<h1>Name</h1>\n<p>Hello <b>you</b></p>\n</div>\n\nMore');
  assert.equal(html("It is <strong>the first. </strong>Then <i>more</i>.<b></b>"), "<p>It is <strong>the first.</strong> Then <em>more</em>.</p>");
  assert.equal(out, "<h3>Name</h3><p>Hello <strong>you</strong></p><p>More</p>");
});

test("hostile input does not hang the page", () => {
  const start = performance.now();
  for (const source of ["<a>".repeat(70_000), "`".repeat(70_000), "[".repeat(70_000), "<script".repeat(20_000), "<img ".repeat(20_000), "**a ".repeat(20_000), "> ".repeat(30_000)]) {
    try {
      html(source);
    } catch (error) {
      assert.fail(`${source.slice(0, 8)}: ${error}`);
    }
  }
  assert.ok(performance.now() - start < 5000, `${Math.round(performance.now() - start)} ms`);
});
