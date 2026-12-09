import { Marked, Renderer } from "marked";

const MAX_CACHE_ENTRIES = 80;
const CACHEABLE_LENGTH = 16_384;
const cache = new Map<string, string>();

const escapeText = (text: string) => text.replace(/[&<>"']/g, character =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[character]!);

function safeLink(href: string) {
  try {
    const target = new URL(href);
    return ["https:", "http:", "mailto:"].includes(target.protocol) ? target.href : undefined;
  } catch {
    return undefined;
  }
}

const renderer = new Renderer();
renderer.html = ({ text }) => escapeText(text);
renderer.image = ({ text }) => escapeText(text);
renderer.link = function ({ href, tokens }) {
  const label = this.parser.parseInline(tokens);
  const target = safeLink(href);
  return target ? `<a href="${escapeText(target)}" target="_blank" rel="noopener noreferrer">${label}</a>` : label;
};
const markdown = new Marked({ async: false, gfm: true, renderer });

/** Keep a bounded cache of completed renders for the conversation timeline. */
export function renderMarkdown(source: string): string {
  const previous = cache.get(source);
  if (previous !== undefined) {
    cache.delete(source);
    cache.set(source, previous);
    return previous;
  }
  const html = markdown.parse(source, { async: false });
  if (source.length <= CACHEABLE_LENGTH) {
    cache.set(source, html);
    if (cache.size > MAX_CACHE_ENTRIES) cache.delete(cache.keys().next().value!);
  }
  return html;
}
