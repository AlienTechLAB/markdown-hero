// Turns the formatted view back into Markdown. This runs as one function each
// time, as variables do not last between calls; see formatted.rs for the rest.
//
// Returns one record per block, with its number, "same" or "new", and its
// Markdown. The separators cannot be part of a text file.
((isStart, id) => {
  const body = document.body;
  // The page of another document may still be there, or this one be started.
  if (body.dataset.document !== id || isStart && body.dataset.editing) return null;

  const hash = text => {
    let a = 5381, b = 52711;
    for (let i = 0; i < text.length; i++) {
      a = Math.imul(a, 33) ^ text.charCodeAt(i);
      b = Math.imul(b, 31) ^ text.charCodeAt(i);
    }
    return `${text.length} ${a} ${b}`;
  };
  const isBlock = node => /^(P|DIV|H[1-6]|UL|OL|LI|PRE|BLOCKQUOTE|TABLE|HR)$/.test(node.nodeName);
  const longest = (text, character) =>
    Math.max(0, ...[...text].reduce((runs, c) => {
      if (c === character) runs[runs.length - 1]++; else runs.push(0);
      return runs;
    }, [0]));

  // Only what would otherwise become markup.
  const escape = (text, inTable) => {
    text = text
      .replace(/\\(?=[!-/:-@[-`{-~]|$)/g, "\\\\")
      .replace(/[*`]/g, "\\$&")
      .replace(/~(?=~)|(?<=~)~/g, "\\~")
      .replace(/_/g, (_, at, text) => {
        const isWord = c => c !== undefined && /[\p{L}\p{N}]/u.test(c);
        return isWord(text[at - 1]) && isWord(text[at + 1]) ? "_" : "\\_";
      })
      .replace(/\[(?=[^\]]*\][(:[])|\[(?=\^)/g, "\\[")
      .replace(/<(?=[a-zA-Z/!?])/g, "\\<")
      .replace(/&(?=#?\w+;)/g, "\\&");
    return inTable ? text.replace(/\|/g, "\\|") : text;
  };
  const wrap = (mark, text) => {
    const [, before, inner, after] = text.match(/^(\s*)([^]*?)(\s*)$/);
    return inner ? before + mark + inner + mark + after : text;
  };
  const readable = address => address.replace(/(%[89a-f][0-9a-f])+/gi, part => {
    try { return decodeURIComponent(part); } catch { return part; }
  });
  const target = node => {
    let address = readable(
      node.getAttribute("href") ?? node.dataset.src ?? node.getAttribute("src") ?? "");
    if (/[\s()<>]/.test(address) || !address) address = `<${address.replace(/[<>]/g, "\\$&")}>`;
    const title = node.getAttribute("title");
    return address + (title ? ` "${title.replace(/["\\]/g, "\\$&")}"` : "");
  };

  const inline = (nodes, style) => {
    let result = "";
    for (const node of nodes) {
      if (node.nodeType === Node.TEXT_NODE) {
        result += escape(node.data.replace(/\u00a0/g, " "), style.table);
        continue;
      }
      if (node.nodeType !== Node.ELEMENT_NODE) {
        if (node.nodeType === Node.COMMENT_NODE) result += `<!--${node.data}-->`;
        continue;
      }
      // WebKit turns code that it inserts into this.
      const isCode = node.nodeName === "SPAN" && /monospace/.test(node.style.fontFamily);
      const inner = extra => inline(node.childNodes, { ...style, ...extra });
      switch (isCode ? "CODE" : node.nodeName) {
        case "B": case "STRONG":
          result += style.bold ? inner() : wrap("**", inner({ bold: true }));
          break;
        case "I": case "EM":
          result += style.italic ? inner() : wrap("*", inner({ italic: true }));
          break;
        case "S": case "DEL": case "STRIKE":
          result += style.strike ? inner() : wrap("~~", inner({ strike: true }));
          break;
        case "CODE": case "TT": {
          let text = node.textContent.replace(/\u00a0/g, " ");
          if (!text) break;
          if (style.table) text = text.replace(/\|/g, "\\|");
          const fence = "`".repeat(longest(text, "`") + 1);
          const isPadded = /^`|`$/.test(text) || /^ .* $/.test(text) && text.trim();
          result += fence + (isPadded ? ` ${text} ` : text) + fence;
          break;
        }
        case "A": {
          const text = node.textContent, address = node.getAttribute("href");
          if (address === null) { result += inner(); break; }
          const isBare = [text, `mailto:${text}`, `http://${text}`].includes(address)
            && /^(https?:\/\/|www\.)|@/.test(text);
          result += isBare ? text : wrap("", `[${inner()}](${target(node)})`);
          break;
        }
        case "IMG":
          result += `![${escape(node.getAttribute("alt") ?? "", style.table)}](${target(node)})`;
          break;
        case "BR":
          result += style.oneLine ? " " : "\\\n";
          break;
        case "INPUT":
          result += node.hasAttribute("checked") ? "[x]" : "[ ]";
          break;
        case "SPAN": case "FONT":
          result += inner();
          break;
        case "SUP":
          if (node.classList.contains("footnote-ref")) {
            const name = node.firstElementChild.getAttribute("href").slice("#fn-".length);
            result += `[^${decodeURIComponent(name)}]`;
            break;
          }
          // Falls through.
        default: {
          const [start, end] = node.cloneNode(false).outerHTML.split(/(?=<\/[^>]*>$)/);
          result += start + inner() + (end ?? "");
        }
      }
    }
    return result;
  };

  const paragraph = nodes => {
    // The last line break only makes room for the cursor.
    nodes = [...nodes];
    while (nodes.length && nodes.at(-1).nodeName === "BR") nodes.pop();
    return inline(nodes, {}).trim().split("\n").map(line => line.trimStart()
      .replace(/^(#{1,6}(?=\s|$)|[-+](?=\s|$)|>|(-+|=+|:?-+:?)(?=\s*$))/, "\\$&")
      .replace(/^(\d+)([.)])(?=\s|$)/, "$1\\$2")
      .replace(/^\|/, "\\|")).join("\n");
  };
  const oneLine = (nodes, style) =>
    inline(nodes, { ...style, oneLine: true }).replace(/\s*\n\s*/g, " ").trim();
  const indent = (text, first, rest) =>
    text.split("\n").map((line, at) => (at ? (line && rest) : first) + line).join("\n");

  const list = (node, style) => {
    // Editing can put a list next to the item it belongs to.
    const items = [];
    for (const child of node.children) {
      if (child.nodeName === "LI" || !items.length) items.push([child]);
      else items.at(-1).push(child);
    }
    const isLoose = items.some(([item]) => [...item.children].some(child => child.nodeName === "P"));
    let number = Number(node.getAttribute("start") ?? 1);
    return items.map(parts => {
      const texts = parts.flatMap(part => part.nodeName === "LI" ? blocks(part, style) : block(part, style));
      const marker = node.nodeName === "OL" ? `${number++}${style.delimiter}` : style.bullet;
      const text = texts.join(isLoose ? "\n\n" : "\n");
      return text ? indent(text, `${marker} `, " ".repeat(marker.length + 1)) : marker;
    }).join(isLoose ? "\n\n" : "\n");
  };

  const table = node => {
    const rows = [...node.rows].map(row =>
      [...row.cells].map(cell => oneLine(cell.childNodes, { table: true })));
    const width = rows[0].length;
    const aligned = [...node.rows[0].cells].map(cell => cell.getAttribute("align"));
    const sizes = aligned.map((_, column) =>
      Math.max(3, ...rows.map(row => [...(row[column] ?? "")].length)));
    const line = cells => `| ${cells.join(" | ")} |`;
    const lines = rows.map(row => line(sizes.map((size, column) => {
      const text = row[column] ?? "";
      return text + " ".repeat(size - [...text].length);
    })));
    lines.splice(1, 0, line(sizes.map((size, column) => {
      const start = /left|center/.test(aligned[column]) ? ":" : "-";
      const end = /right|center/.test(aligned[column]) ? ":" : "-";
      return start + "-".repeat(size - 2) + end;
    })));
    return width ? lines.join("\n") : "";
  };

  const code = (node, style) => {
    let text = "";
    const add = node => {
      if (node.nodeName === "BR") text += "\n";
      else if (node.nodeType === Node.TEXT_NODE) text += node.data;
      else node.childNodes.forEach(add);
    };
    add(node);
    text = text.replace(/\u00a0/g, " ").replace(/\n$/, "");
    const language = node.querySelector("code")?.className.match(/language-(\S+)/)?.[1] ?? "";
    const fence = "`".repeat(Math.max(3, longest(text, "`") + 1));
    return `${fence}${style.info ?? language}\n${text ? `${text}\n` : ""}${fence}`;
  };

  // The Markdown of a block, as a list as it may turn out to be several.
  const block = (node, style) => {
    switch (node.nodeName) {
      case "UL": case "OL": return [list(node, style)];
      case "PRE": return [code(node, style)];
      case "HR": return ["---"];
      case "TABLE": return [table(node)];
      case "BLOCKQUOTE":
        return [blocks(node, style).join("\n\n").split("\n").map(line => `> ${line}`.trimEnd()).join("\n")];
      case "DIV": case "LI": return blocks(node, style);
      case "P": return [...node.children].some(isBlock) ? blocks(node, style) : [paragraph(node.childNodes)];
      default: {
        const text = oneLine(node.childNodes, {}).replace(/(#+)$/, "\\$1");
        return [text && `${"#".repeat(Number(node.nodeName[1]))} ${text}`];
      }
    }
  };
  const blocks = (parent, style) => {
    const result = [];
    let run = [];
    const finish = () => {
      if (run.length) result.push(paragraph(run));
      run = [];
    };
    for (const node of parent.childNodes) {
      if (isBlock(node)) {
        finish();
        result.push(...block(node, style));
      } else {
        run.push(node);
      }
    }
    finish();
    return result.filter(text => text);
  };

  const records = [];
  for (const node of body.childNodes) {
    const data = node.dataset ?? {};
    const isKnown = data.block !== undefined;
    if (isStart && isKnown && !data.original) data.original = hash(node.innerHTML);
    const isSame = isKnown && data.original === hash(node.innerHTML);
    let text = "";
    if (isStart || !isSame) {
      const style = {
        bullet: data.bullet ?? "-", delimiter: data.delimiter ?? ".", info: data.info,
      };
      const nodes = isKnown || !isBlock(node) ? node : { childNodes: [node] };
      text = node.nodeType === Node.TEXT_NODE ? paragraph([node])
        : node.nodeType === Node.ELEMENT_NODE ? blocks(nodes, style).join("\n\n") : "";
    }
    if (isSame || text) records.push([data.block ?? "", isSame ? "same" : "new", text].join("\u001f"));
  }
  if (isStart) {
    body.dataset.editing = "yes";
    body.contentEditable = "true";
    document.execCommand("defaultParagraphSeparator", false, "p");
    document.execCommand("styleWithCSS", false, false);
    // Backspace or Delete next to a locked block would remove it unnoticed. It
    // can still be selected and deleted.
    body.addEventListener("beforeinput", event => {
      if (!event.inputType.startsWith("delete") || !getSelection().isCollapsed) return;
      const locked = [...body.querySelectorAll("[data-block][contenteditable=false]")];
      if (event.getTargetRanges().some(({ startContainer, startOffset, endContainer, endOffset }) => {
        const range = document.createRange();
        range.setStart(startContainer, startOffset);
        range.setEnd(endContainer, endOffset);
        return locked.some(block => range.intersectsNode(block));
      })) event.preventDefault();
    });
  }
  // Printing makes everything smaller if a table is too wide for the paper, by
  // half at most. Do the same here, so that this looks like Page View.
  const style = getComputedStyle(body), smallest = 5.5 * 96 / 72;
  const limit = body.getBoundingClientRect().right - parseFloat(style.paddingRight);
  for (let tries = 0; tries < 5; tries++) {
    const excess = Math.max(1, ...[...body.querySelectorAll("table")].map(table => {
      const { left, right } = table.getBoundingClientRect();
      return (right - left) / (limit - left);
    }));
    const size = parseFloat(style.fontSize);
    if (excess < 1.001 || size <= smallest) break;
    body.style.fontSize = `${Math.max(smallest, size / excess * .998)}px`;
  }
  return records.join("\u001e");
})
