import { marked, type Token, type Tokens } from "marked";
import { h, type ComponentChild } from "preact";

// Mod descriptions are written by strangers. They become elements chosen here, never HTML, so nothing in them can run.

const link = (href: string): string | null => (/^https?:\/\//i.test(href) ? href : null);

/** The browser talks to no other site: images come through the daemon, which only fetches from Modrinth. */
export function imageUrl(src: string): string | null {
  return /^https:\/\/cdn\.modrinth\.com\//.test(src) ? `/api/modrinth/icon?url=${encodeURIComponent(src)}` : null;
}

const entities: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: "\u00a0", copy: "©", mdash: "—", ndash: "–", hellip: "…" };
function decode(text: string): string {
  return text.replace(/&(#x?[\da-f]+|\w+);/gi, (whole, name: string) => {
    if (name[0] !== "#") return entities[name.toLowerCase()] ?? whole;
    const code = name[1]?.toLowerCase() === "x" ? parseInt(name.slice(2), 16) : parseInt(name.slice(1), 10);
    return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : whole;
  });
}

const attribute = (tag: string, name: string) => {
  const found = new RegExp(`\\s${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, "i").exec(tag);
  return (found?.[1] ?? found?.[2] ?? found?.[3] ?? "").trim();
};

const target = (url: string) => url.replace(/[\s()<>\\]/g, (c) => `%${c.charCodeAt(0).toString(16).padStart(2, "0")}`);

/** Descriptions use HTML for centring and images. What it says is kept as markdown; the tags go. */
export function withoutHtml(html: string): string {
  const code: string[] = [];
  return html
    .replace(/(`+)(?!`)[^\n]*?[^`]\1(?!`)/g, (span) => `\0${code.push(span) - 1}\0`)
    .replace(/<(https?:\/\/[^>\s]+)>/gi, (_, url: string) => `[${url}](${target(url)})`)
    .replace(/<!--[\s\S]*?(-->|$)/g, "")
    .replace(/<(script|style|iframe|svg|noscript|template)\b[\s\S]*?(<\/\1\s*>|$)/gi, "")
    .replace(/<img\b[^>]*>/gi, (tag) => `![${attribute(tag, "alt").replace(/[[\]]/g, "")}](${target(attribute(tag, "src"))})`)
    .replace(/<a\b[^>]*>([\s\S]*?)<\/a\s*>/gi, (tag, inside: string) => `[${inside.trim()}](${target(attribute(tag.slice(0, tag.indexOf(">") + 1), "href"))})`)
    .replace(/<h([1-6])\b[^>]*>/gi, (_, level: string) => `\n\n${"#".repeat(Number(level))} `)
    .replace(/<li\b[^>]*>/gi, "\n- ")
    // Markdown wants the stars right at the words.
    .replace(/<(b|strong|i|em)\b[^>]*>(\s*)([^<]*?)(\s*)<\/\1\s*>/gi, (_, tag: string, before: string, inside: string, after: string) => {
      const stars = /^(b|strong)$/i.test(tag) ? "**" : "*";
      return inside ? before + stars + inside + stars + after : before + after;
    })
    .replace(/<(br|hr)\b[^>]*>/gi, "\n\n")
    .replace(/<\/?(p|div|center|ul|ol|table|tr|h[1-6]|details|summary|blockquote)\b[^>]*>/gi, "\n\n")
    .replace(/<\/?[a-z][^>]*(>|$)/gi, "")
    .replace(/^[ \t]+/gm, "")
    .replace(/\0(\d+)\0/g, (_, i: string) => code[Number(i)] ?? "");
}

/** Deeper nesting than this is an attack, not a description. */
const deepest = 24;

function inline(tokens: Token[] | undefined, depth = 0): ComponentChild[] {
  if (depth > deepest) return [];
  return (tokens ?? []).map((token) => {
    switch (token.type) {
      case "strong":
      case "em":
      case "del":
        return h(token.type, null, inline((token as Tokens.Strong).tokens, depth + 1));
      case "codespan":
        return h("code", null, (token as Tokens.Codespan).text);
      case "br":
        return h("br", null);
      case "link": {
        const { href, tokens } = token as Tokens.Link;
        const url = link(href);
        return url ? h("a", { href: url, target: "_blank", rel: "noopener noreferrer nofollow" }, inline(tokens, depth + 1)) : inline(tokens, depth + 1);
      }
      case "image": {
        const { href, text } = token as Tokens.Image;
        const url = imageUrl(href);
        // A picture from elsewhere is usually a badge. Its text would only be noise.
        return url ? h("img", { src: url, alt: decode(text), loading: "lazy" }) : null;
      }
      case "html":
        return /^<br\b/i.test(token.raw) ? h("br", null) : null;
      case "text":
      case "escape":
        return (token as Tokens.Text).tokens ? inline((token as Tokens.Text).tokens) : decode((token as Tokens.Text).text);
      default:
        return decode(token.raw);
    }
  });
}

function blocks(tokens: Token[], nesting = 0): ComponentChild[] {
  if (nesting > deepest) return [];
  return tokens.map((token) => {
    switch (token.type) {
      case "heading": {
        // The page itself has h1 and h2.
        const { depth, tokens } = token as Tokens.Heading;
        return h(`h${Math.min(6, depth + 2)}`, null, inline(tokens));
      }
      case "paragraph":
        return h("p", null, inline((token as Tokens.Paragraph).tokens));
      case "text":
        return (token as Tokens.Text).tokens ? inline((token as Tokens.Text).tokens) : decode((token as Tokens.Text).text);
      case "list": {
        const { ordered, start, items } = token as Tokens.List;
        return h(ordered ? "ol" : "ul", ordered && start ? { start: Number(start) } : null, items.map((item) => h("li", null, blocks(item.tokens, nesting + 1))));
      }
      case "blockquote":
        return h("blockquote", null, blocks((token as Tokens.Blockquote).tokens, nesting + 1));
      case "code":
        return h("pre", { tabIndex: 0 }, h("code", null, (token as Tokens.Code).text));
      case "table": {
        const { header, rows } = token as Tokens.Table;
        const row = (cells: Tokens.TableCell[], tag: "th" | "td") => h("tr", null, cells.map((cell) => h(tag, null, inline(cell.tokens))));
        return h("div", { class: "scroll-x", tabIndex: 0 }, h("table", null, h("thead", null, row(header, "th")), h("tbody", null, rows.map((r) => row(r, "td")))));
      }
      case "hr":
        return h("hr", null);
      default:
        return null;
    }
  });
}

/** HTML blocks can hold anything, so they are turned into markdown first. Code blocks keep theirs: it is text there. */
function flatten(source: string): string {
  return marked.lexer(source).map((token) => (token.type === "code" ? token.raw : /<[a-z!/]/i.test(token.raw) ? `${withoutHtml(token.raw)}\n\n` : token.raw)).join("");
}

export function markdown(source: string): ComponentChild {
  const text = source.slice(0, 70_000);
  try {
    return blocks(marked.lexer(flatten(text)));
  } catch {
    // The parser gives up on absurd nesting. The words are still worth showing.
    return h("p", null, text);
  }
}
