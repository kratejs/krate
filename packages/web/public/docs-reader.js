// Progressive enhancements for kratejs.com. All links and articles work without JS.
(() => {
  if (window.krateDocsReader) return;
  window.krateDocsReader = true;
  const $ = (selector, parent = document) => parent.querySelector(selector);
  const all = (selector, parent = document) => Array.from(parent.querySelectorAll(selector));
  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text) node.textContent = text;
    return node;
  }
  function link(label, href) {
    const a = el("a", "", label);
    a.href = href;
    return a;
  }
  function button(label, handler) {
    const b = el("button", "", label);
    b.type = "button";
    b.onclick = handler;
    return b;
  }
  function setting(key, fallback) {
    try { return localStorage.getItem("docs." + key) || fallback; } catch { return fallback; }
  }
  function save(key, value) {
    try { localStorage.setItem("docs." + key, value); } catch { /* private browsing */ }
  }
  function closeSelects(except) {
    for (const wrap of all(".reader-select")) {
      if (wrap === except) continue;
      const trig = $(".reader-select-trigger", wrap);
      const list = $(".reader-select-menu", wrap);
      if (trig) trig.setAttribute("aria-expanded", "false");
      if (list) list.hidden = true;
    }
  }
  function choice(label, options, key, handler) {
    const wrap = el("div", "reader-select");
    wrap.dataset.key = key;
    const saved = setting(key, options[0]);
    let current = options.includes(saved) ? saved : options[0];

    const trigger = el("button", "reader-select-trigger");
    trigger.type = "button";
    trigger.setAttribute("aria-label", label);
    trigger.setAttribute("aria-haspopup", "listbox");
    trigger.setAttribute("aria-expanded", "false");
    const valueEl = el("span", "reader-select-value", current);
    const caret = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    caret.setAttribute("viewBox", "0 0 16 16");
    caret.setAttribute("aria-hidden", "true");
    caret.setAttribute("class", "reader-select-caret");
    const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
    path.setAttribute("d", "M4 6l4 4 4-4");
    path.setAttribute("fill", "none");
    path.setAttribute("stroke", "currentColor");
    path.setAttribute("stroke-width", "1.6");
    path.setAttribute("stroke-linecap", "round");
    path.setAttribute("stroke-linejoin", "round");
    caret.append(path);
    trigger.append(valueEl, caret);

    const list = el("div", "reader-select-menu");
    list.setAttribute("role", "listbox");
    list.setAttribute("aria-label", label);
    list.hidden = true;

    const applyValue = (next) => {
      current = next;
      wrap.dataset.value = next;
      trigger.dataset.value = next;
      valueEl.textContent = next;
      for (const opt of list.children) {
        opt.setAttribute("aria-selected", String(opt.dataset.value === next));
      }
      handler(next);
    };

    const setOpen = (open) => {
      if (open) closeSelects(wrap);
      trigger.setAttribute("aria-expanded", String(open));
      list.hidden = !open;
      if (open) {
        const selected = list.querySelector('[aria-selected="true"]') || list.firstElementChild;
        selected?.focus();
      }
    };

    for (const name of options) {
      const opt = el("button", "reader-select-option", name);
      opt.type = "button";
      opt.setAttribute("role", "option");
      opt.dataset.value = name;
      opt.setAttribute("aria-selected", String(name === current));
      opt.onclick = (e) => {
        e.stopPropagation();
        save(key, name);
        setOpen(false);
        trigger.focus();
        for (const other of all(`.reader-select[data-key="${key}"]`)) {
          other.dispatchEvent(new CustomEvent("reader-sync", { detail: name }));
        }
      };
      opt.onkeydown = (e) => {
        const items = Array.from(list.children);
        const idx = items.indexOf(opt);
        if (e.key === "ArrowDown") { e.preventDefault(); items[(idx + 1) % items.length]?.focus(); }
        else if (e.key === "ArrowUp") { e.preventDefault(); items[(idx - 1 + items.length) % items.length]?.focus(); }
        else if (e.key === "Enter" || e.key === " ") { e.preventDefault(); opt.click(); }
        else if (e.key === "Escape") { e.preventDefault(); setOpen(false); trigger.focus(); }
        else if (e.key === "Tab") { setOpen(false); }
      };
      list.append(opt);
    }

    trigger.onclick = (e) => {
      e.stopPropagation();
      setOpen(list.hidden);
    };
    trigger.onkeydown = (e) => {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        setOpen(true);
      }
    };

    wrap.addEventListener("reader-sync", (e) => applyValue(e.detail));
    wrap.append(trigger, list);
    applyValue(current);
    return wrap;
  }
  async function copy(b, value) {
    const label = b.textContent;
    try {
      await navigator.clipboard.writeText(await value);
      b.textContent = "Copied";
    } catch { b.textContent = "Copy failed"; }
    setTimeout(() => { b.textContent = label; }, 1600);
  }
  function menu(title) {
    const details = el("details", "reader-menu");
    const summary = el("summary", "", title);
    const panel = el("div", "reader-panel");
    details.append(summary, panel);
    return { details, panel };
  }
  async function articleTools(main, slug) {
    const head = $(".docs-page-head", main);
    if (!head) return;
    $(".reader-tools", head)?.remove();
    const platform = slug.startsWith("native/") || slug === "native" ? "Native" : "Web";
    const home = platform === "Native" ? "/docs/native/" : "/docs/";
    const crumb = $(".breadcrumbs", head) || el("nav", "breadcrumbs");
    const active = $(".sidebar-nav a.active");
    const group = active?.closest(".sidebar-section");
    const groupName = group && $(".sidebar-label", group).textContent;
    const page = $(".breadcrumbs .current", head)?.textContent || $("h1", main)?.textContent;
    crumb.replaceChildren(link(platform, home));
    if (group && groupName !== page) {
      const first = $("a", group);
      if (first && first !== active) crumb.append(el("span","sep"," / "),link(groupName,first.href));
    }
    if (page && location.pathname !== home) crumb.append(el("span","sep"," / "),el("span","current",page));
    if (!crumb.parentNode) head.prepend(crumb);
    const tools = el("div", "reader-tools");
    head.append(tools);
    const wide = button("Wide", () => {
      const on = main.classList.toggle("reader-wide");
      wide.textContent = on ? "Standard" : "Wide";
      wide.setAttribute("aria-pressed", String(on));
      save("wide", String(on));
    });
    wide.title = "Reading width";
    wide.className = "reader-width";
    if (setting("wide") === "true") wide.click();
    tools.append(wide);
    const { details, panel } = menu("Page");
    tools.append(details);
    const base = "/reader-data/current/" + slug + ".md";
    const versions = await fetch("/reader-data/versions.json").then(r => r.json()).catch(() => ({}));
    const raw = $(".docs-copy-page", main)?.action || (versions[slug] && base);
    if (raw) {
      if (!$(".docs-copy-page", main)) panel.append(button("Copy Markdown", e => copy(e.currentTarget, fetch(raw).then(r => {
        if (!r.ok) throw new Error("Markdown unavailable");
        return r.text();
      }))));
      panel.append(link("View Markdown", raw));
    }
    panel.append(button("Copy page link", e => copy(e.currentTarget, location.href)),
      link("AI index · llms.txt", "/llms.txt"),link("Full text", "/llms-full.txt"),
      link("MCP setup", "/docs/features/mcp/"),link("Release notes", "/docs/guides/releases/"));
  }

  function commands(source, pm) {
    if (pm === "npm") return source;
    const exec = { pnpm: "pnpm dlx", yarn: "yarn dlx", bun: "bunx" }[pm];
    return source.replace(/^(\s*)npx (create-krate-app|@krate\/core@alpha)/gm, "$1" + exec + " $2")
      .replace(/^(\s*)npx krate\b/gm, "$1" + ({pnpm:"pnpm exec", yarn:"yarn", bun:"bunx"})[pm] + " krate")
      .replace(/^(\s*)npm (install|i)(?= +[^#\s-]| +(-D|--save-dev) )/gm, "$1" + pm + " add")
      .replace(/^(\s*)npm (run|install)\b/gm,"$1" + pm + " $2");
  }
  // Only switch complete examples we maintain in both styles. Never
  // substitute tokens inside arbitrary user-facing TypeScript.
  function syntaxPair(source) {
    if (!source.includes("export default function")) return;
    if (/function (Counter|Books)\(\)/.test(source) && source.includes("useState(0)") &&
        source.includes('import { useState } from "react"') &&
        (source.includes("Count: {count}") || source.includes("Books finished: {finished}") || source.includes("// src/pages/counter.tsx"))) {
      return { React: "React", Krate: "Krate" };
    }
  }
  // Transform a cloned highlighted React DOM tree into Krate syntax while
  // preserving every syntax-highlighting span and line highlight.
  function renderKrateNodes(originalNodes) {
    const frag = document.createDocumentFragment();
    for (const n of originalNodes) frag.append(n.cloneNode(true));
    const spans = Array.from(frag.querySelectorAll("span"));
    for (const span of spans) {
      if (span.children.length > 0) continue;
      const t = span.textContent;
      if (t === "useState") {
        span.textContent = "createSignal";
      } else if (t === '"react"' || t === "'react'") {
        span.textContent = t[0] + "@krate/runtime" + t[0];
      } else if (t === "className") {
        span.textContent = "class";
      } else if ((t === "count" || t === "finished") &&
        span.previousSibling?.textContent?.endsWith("{") &&
        span.nextSibling?.textContent?.startsWith("}")) {
        const parens = el("span", "p", "()");
        span.after(parens);
      }
    }
    return frag;
  }
  async function playground(source) {
    const active = "src/pages/index.tsx";
    const json = JSON.stringify({v:1, files:{[active]:source},active});
    const stream = new Blob([json]).stream().pipeThrough(new CompressionStream("deflate-raw"));
    const bytes = new Uint8Array(await new Response(stream).arrayBuffer());
    const hash = btoa(String.fromCharCode(...bytes)).replaceAll("+","-").replaceAll("/","_").replace(/=+$/,"");
    location.assign("/playground/#code=" + hash);
  }
  function preview(after, source) {
    const box = el("section","reader-preview");
    const label = el("span","",source.includes("Books finished") ? "Books finished" : "Count");
    const count = el("output","","0");
    let value = 0;
    box.append(label,count,button(source.includes("Books finished") ? "Finished a book" : "Increment", () => {
      count.textContent = String(++value);
      if (!matchMedia("(prefers-reduced-motion: reduce)").matches) count.animate([{transform:"scale(1.2)"},{transform:"none"}],220);
    }),button("Reset", () => {value=0; count.textContent="0";}));
    after.after(box);
  }
  function codeBlocks(main) {
    for (const block of all(".krate-code-block",main)) {
      if (block.dataset.readerEnhanced) continue;
      block.dataset.readerEnhanced = "true";
      const code = $("pre code",block), header = $(".krate-code-header",block);
      if (!code || !header) continue;
      const source = code.textContent;
      const lang = code.className.replace("language-","");
      const title = $(".krate-code-title",header);
      const file = source.match(/^\s*(?:\/\/|#|\/\*)\s*([\w./-]+\.\w+)(?:\s|\*\/|$)/)?.[1];
      if (title && !title.textContent.trim()) title.textContent = file || (lang === "sh" ? "Terminal" : lang.toUpperCase());
      if (title) title.dataset.kind = /^(bash|sh|shell)$/.test(lang) ? "shell" : "code";
      const original = [...code.childNodes].map(n=>n.cloneNode(true));
      const renderText = text => {
        if (text === source) code.replaceChildren(...original.map(n=>n.cloneNode(true)));
        else code.textContent = text;
      };
      const pair = syntaxPair(source);
      if (pair) {
        header.insertBefore(choice("Example syntax",["React","Krate"],"syntax",s => {
          if (s === "Krate") code.replaceChildren(renderKrateNodes(original));
          else code.replaceChildren(...original.map(n=>n.cloneNode(true)));
        }), header.lastElementChild);
      }
      if (/^\s*(?:npm (?:install|run|i)\b|npx (?:krate|create-krate-app|@krate\/core@alpha))/m.test(source) && !/npm (?:install|i) -g/.test(source))
        header.insertBefore(choice("Package manager",["npm","pnpm","yarn","bun"],"pm",pm=>renderText(commands(source,pm))),header.lastElementChild);
      if ($(".reader-select",header)) {
        const old = $(".krate-code-copy",header);
        const b = button("Copy",() => copy(b,code.textContent));
        b.className = "reader-copy";
        old?.replaceWith(b);
      }
      const lines = source.split("\n");
      if (lang === "diff") code.replaceChildren(...lines.map((line,i)=>el("span",line.startsWith("+")?"added":line.startsWith("-")?"removed":"",line + (i===lines.length-1?"":"\n"))));
      if (lines.length > 22) {
        block.classList.add("reader-folded");
        const toggle = button("Show all " + lines.length + " lines", () => {
          const folded = block.classList.toggle("reader-folded");
          toggle.textContent = folded ? "Show all " + lines.length + " lines" : "Collapse";
          toggle.setAttribute("aria-expanded",String(!folded));
        });
        toggle.className = "reader-expand";
        toggle.setAttribute("aria-expanded","false");
        block.append(toggle);
      }
      if (pair || (lang === "tsx" && source.includes("export default function") &&
        !/from\s+['"](?!react['"]|@krate\/(?:runtime|components)['"])|import\s*['"]|@server|@runtime/.test(source) && source.length < 10000)) {
        const actions = el("div","reader-run");
        if (window.CompressionStream) actions.append(button("Open in Playground ↗",()=>playground(code.textContent)));
        actions.append(link("Repo in VS Code ↗","vscode://github.remotehub/open/kratejs/krate"));
        block.append(actions);
        if (pair) preview(block,source);
      }
    }
  }

  function explore(main,slug) {
    const mount = $(".docs-content:not(.docs-title)",main);
    if (!mount) return;
    if (slug === "native" || slug === "index") {
      main.classList.add("reader-home");
      const list = $("ul",mount);
      list?.classList.add("reader-cards");
      if (list) for (const li of list.children) {
        const a = $("a",li);
        if (!a) continue;
        const desc = li.textContent.slice(a.textContent.length).replace(/^\s*·\s*/,"");
        a.append(el("span","",desc));
        li.replaceChildren(a);
      }
    }
    if (slug === "native" || slug === "native/sdk-ui") {
      const demo = el("div","reader-preview");
      const input = el("input");
      input.value = "Hello from Krate";
      input.setAttribute("aria-label","Text to copy");
      demo.append(input,button("Copy to clipboard",e=>copy(e.currentTarget,input.value)));
      if (slug === "native") all(".krate-code-block",mount)[1]?.after(demo);
      else mount.prepend(demo);
    }
    if (slug === "reference/diagnostics") {
      const input = el("input","reader-filter");
      input.type = "search";
      input.placeholder = "Filter by code, message or suggested fix…";
      input.setAttribute("aria-label","Filter diagnostic codes");
      const status = el("p");
      status.setAttribute("role","status");
      const results = el("div","reader-results");
      const entries = all("h3",mount).filter(h=>/^KR\d+/.test(h.textContent.trim())).map(h=>{
        const nodes = [];
        for(let n=h.nextElementSibling;n && !/^H[23]$/.test(n.tagName);n=n.nextElementSibling) nodes.push(n.textContent);
        return {h, text:nodes.join(" ")};
      });
      input.oninput = () => {
        const q = input.value.trim().toLowerCase();
        const matches = entries.filter(({h,text})=> (h.textContent+" "+text).toLowerCase().includes(q));
        results.replaceChildren();
        for (const {h,text} of matches.slice(0,15)) {
          const a = link(h.textContent, "#"+h.id);
          a.append(el("span","",text.slice(0,160)));
          results.append(a);
        }
        status.textContent = matches.length + " matching diagnostics" + (matches.length>15 ? " · showing 15" : "");
        results.hidden = status.hidden = !q;
      };
      mount.prepend(input,status,results);
      input.oninput();
    }
    if (slug === "core-concepts/routing" || slug === "first-route") {
      const lab = el("div","reader-preview");
      const path = el("input");
      path.value = "/books/42";
      path.setAttribute("aria-label","Test URL path");
      const result = el("output");
      path.oninput = () => {
        const match = /^\/books\/([^/?#]+)\/?$/.exec(path.value);
        result.textContent = match ? "books/[id].tsx → id = " + match[1] :
          /^\/books\/?$/.test(path.value) ? "books/index.tsx" : path.value === "/" ? "index.tsx" : "404 · no matching page";
      };
      path.oninput();
      lab.append(el("strong","","Sample router"),path,result);
      mount.prepend(lab);
    }
  }
  function init() {
    const main = $(".docs-main");
    if (!main) return;
    const slug = location.pathname.replace(/^\/docs\/?/,"").replace(/\/$/,"") || "index";
    if (main.dataset.enhanced === slug && $(".reader-tools", main)) return;
    main.dataset.enhanced = slug;
    main.classList.remove("reader-home");
    articleTools(main,slug);
    codeBlocks(main);
    explore(main,slug);
  }
  document.addEventListener("click",e=>{
    for (const details of all(".reader-menu[open]")) if (!details.contains(e.target)) details.open=false;
    if (!e.target.closest(".reader-select")) closeSelects();
  });
  document.addEventListener("keydown",e=>{
    if (e.key === "Escape") {
      closeSelects();
      for(const d of all(".reader-menu[open]")) {d.open=false; $("summary",d).focus();}
    }
    if (!e.altKey || !e.shiftKey || e.metaKey || e.ctrlKey || e.defaultPrevented ||
        e.target.closest("input,textarea,select,[contenteditable],dialog") || $("dialog[open]")) return;
    const anchor = e.key==="ArrowLeft" ? $(".docs-nav .nav-prev") : e.key==="ArrowRight" ? $(".docs-nav .nav-next") : null;
    if (anchor) { e.preventDefault(); anchor.click(); }
  });
  const scheduleInit = () => requestAnimationFrame(init);
  window.addEventListener("krate:navigate", scheduleInit);
  window.addEventListener("krate:navigate-end", scheduleInit);
  window.addEventListener("pageshow", (e) => { if (e.persisted) init(); });
  // The page binds itself to the elements the server sent, so they are only
  // changed after that: its script has asked for its module before this does.
  const start = () => {
    const page = $("script[data-krate-page]");
    const later = () => setTimeout(init);
    if (page) import(page.src).then(() => import(page.dataset.kratePage)).then(later,later);
    else init();
  };
  if (document.readyState==="loading") document.addEventListener("DOMContentLoaded",start);
  else start();
})();
