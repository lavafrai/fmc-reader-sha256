// Local preview of the Markdown subset in reader-layout. Only fixed tags become HTML.
(() => {
  "use strict";

  const entities = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };
  const escape = text => text.replace(/[&<>"']/g, ch => entities[ch]);
  const utf8 = new TextEncoder();
  const fits = (s, n) => s.length * 3 <= n || (s.length <= n && utf8.encode(s).length <= n);
  const tags = {
    "*": "em", "_": "em", "**": "strong", "__": "strong", "~~": "del", "==": "mark",
    "<ins>": "ins", "<sub>": "sub", "<sup>": "sup"
  };

  function destination(text, start) {
    // Many unfinished links can share the same lookahead window.
    const probe = text.slice(start, start + 1025);
    if (!probe.includes(")")) return "";
    let depth = 0;
    for (let i = 0; i < probe.length; i++) {
      if (/[\s\x00-\x1f\x7f]/.test(probe[i])) break;
      if (probe[i] === "(") depth++;
      if (probe[i] === ")") {
        if (!depth) return probe.slice(0, i);
        depth--;
      }
    }
    return "";
  }

  function inline(text, links = true) {
    const out = [], stack = [];
    // Code, escaped punctuation and links are consumed before pairing emphasis.
    const parts = /\\[!-/:-@\[-`{-~]|(`{1,2})(.{1,382}?)\1|(!?)\[((?:\\.|[^\[\]\\]){1,382})\]\(|<((?:https?:\/\/|mailto:)[^\s<>]{1,1024})>|<\/?(?:ins|sub|sup)>|\*+|_+|~{2,}|={2,}/g;
    let pos = 0, match;
    while ((match = parts.exec(text))) {
      const [raw, ticks, code, image, label, auto] = match;
      const at = match.index;
      out.push(escape(text.slice(pos, at)));
      pos = parts.lastIndex;
      if (raw[0] === "\\") {
        out.push(escape(raw[1]));
      } else if (ticks) {
        out.push(fits(raw, 384) ? `<code>${escape(code)}</code>` : escape(raw));
      } else if (auto || label) {
        const url = auto || destination(text, pos);
        if (!links || !url || !fits(url, 1024) || (label && !fits(label, 384))) {
          out.push(escape(raw));
          continue;
        }
        if (!auto) pos = parts.lastIndex = pos + url.length + 1;
        const body = auto ? escape(url) : inline(label, false);
        out.push(image ? body : `<button type="button" class="mdlink" data-url="${escape(url)}">${body}</button>`);
      } else if (raw[0] !== "<" && !tags[raw] && raw !== "***" && raw !== "___") {
        out.push(escape(raw));
      } else {
        // Keep unmatched delimiters literal. A triple run can close two nested spans.
        while (stack.length && at - stack[0].at >= 384) stack.shift();
        const prev = text[at - 1] || "", next = text[pos] || "";
        const canOpen = !raw.startsWith("</") && next && !/\s/.test(next)
          && !(raw[0] === "_" && /[\p{L}\p{N}]/u.test(prev));
        const canClose = !/\s/.test(prev) && (raw[0] !== "<" || raw.startsWith("</"))
          && !(raw[0] === "_" && /[\p{L}\p{N}]/u.test(next));
        const markers = raw.length === 3 ? [raw.slice(0, 2), raw[0]] : [raw.replace("</", "<")];
        if (canClose && stack.at(-1)?.key === raw[0]) markers.reverse();
        for (const key of markers) {
          const top = stack.at(-1);
          const tag = tags[key];
          if (canClose && top?.key === key && at > top.end && fits(text.slice(top.at, pos), 384)) {
            stack.pop();
            out[top.index] = `<${tag}>`;
            out.push(`</${tag}>`);
          } else {
            if (canOpen && stack.length < 4) stack.push({ key, at, end: pos, index: out.length });
            out.push(escape(raw.length === 3 ? key : raw));
          }
        }
      }
    }
    out.push(escape(text.slice(pos)));
    return out.join("");
  }

  window.renderMarkdown = function (source) {
    const out = [], lists = [];
    let quotes = 0, paragraph = false, fence = "";
    function closeLists(depth) {
      while (lists.length > depth) out.push(`</li></${lists.pop()}>`);
    }
    function closeBlock() {
      closeLists(0);
      if (paragraph) out.push("</p>");
      paragraph = false;
    }

    // Match original line endings so data-at always indexes the unmodified JS string.
    for (const row of source.matchAll(/([^\r\n]*)(?:\r\n?|\n|$)/g)) {
      if (row.index === source.length) break;
      const line = row[1];
      const delimiter = /^[ \t]{0,3}(`{3,}|~{3,})/.exec(line)?.[1];
      if (fence) {
        if (delimiter?.startsWith(fence) && line.trim() === delimiter) {
          out.push("</code></pre>");
          fence = "";
        } else {
          out.push(escape(line), row[0].length > line.length ? "\n" : "");
        }
        continue;
      }

      const prefix = /^[ \t]*(?:>[ \t]*){1,2}/.exec(line)?.[0] || "";
      const level = prefix.split(">").length - 1;
      if (quotes !== level) {
        closeBlock();
        out.push((quotes > level ? "</blockquote>" : "<blockquote>").repeat(Math.abs(quotes - level)));
        quotes = level;
      }
      const rest = line.slice(prefix.length);
      const body = rest.trimStart();
      const heading = /^(#{1,6})(?:[ \t]+|$)/.exec(body);
      const rule = /^([-*_])(?:[ \t]*\1){2,}[ \t]*$/.test(body);
      const item = /^([-*+]|\d{1,9}[.)])[ \t]+/.exec(body);
      if (!body || delimiter || heading || rule) {
        closeBlock();
        if (delimiter) {
          fence = delimiter;
          out.push("<pre><code>");
        } else if (heading) {
          const tag = "h" + heading[1].length;
          out.push(`<${tag}>${inline(body.slice(heading[0].length))}</${tag}>`);
        } else if (rule) out.push("<hr>");
      } else if (item) {
        if (paragraph) closeBlock();
        const depth = lists.length && /^(?:  |\t)/.test(rest) ? 2 : 1;
        const type = item[1].length === 1 ? "ul" : "ol";
        closeLists(depth);
        if (lists.length === depth && lists[depth - 1] !== type) closeLists(depth - 1);
        if (lists.length < depth) {
          const number = parseInt(item[1], 10);
          out.push(type === "ol" && number !== 1 ? `<ol start="${number}">` : `<${type}>`);
          lists.push(type);
        } else out.push("</li>");
        const value = body.slice(item[0].length);
        const task = type === "ul" && /^\[([ xX])\](?:[ \t]+|$)/.exec(value);
        if (task) {
          const at = row.index + line.length - value.length + 1;
          const checked = task[1] === " " ? "" : " checked";
          out.push(`<li class="task"><input type="checkbox" data-at="${at}"${checked}>`, inline(value.slice(task[0].length)));
        } else out.push("<li>", inline(value));
      } else {
        closeLists(0);
        out.push(paragraph ? "<br>" : "<p>", inline(body));
        paragraph = true;
      }
    }
    if (fence) out.push("</code></pre>");
    closeBlock();
    out.push("</blockquote>".repeat(quotes));
    return out.join("");
  };
})();
