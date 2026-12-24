// Runs inside the page, once per command. Refs live on the window until the page navigates.
const manifold = (() => {
  const store = (window.__manifold ??= { n: 0, refs: new Map(), ids: new WeakMap() });
  const clean = (s) => (s || "").replace(/\s+/g, " ").trim();
  const cut = (s, n) => (s.length > n ? s.slice(0, n - 1) + "…" : s);

  const find = (target) => {
    if (!target) throw new Error("missing target");
    const ref = /^@?(e\d+)$/.exec(target);
    if (ref) {
      const el = store.refs.get(ref[1])?.deref();
      if (!el || !el.isConnected) throw new Error(`ref @${ref[1]} is stale; take a new snapshot`);
      return el;
    }
    const el = document.querySelector(target);
    if (!el) throw new Error(`nothing matches ${target}`);
    return el;
  };
  const refOf = (el) => {
    let id = store.ids.get(el);
    if (!id) {
      id = "e" + ++store.n;
      store.ids.set(el, id);
      store.refs.set(id, new WeakRef(el));
    }
    return id;
  };
  const visible = (el) => {
    const r = el.getBoundingClientRect();
    const s = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && s.visibility !== "hidden" && s.display !== "none";
  };

  const TAGS = {
    A: "link", BUTTON: "button", SELECT: "combobox", TEXTAREA: "textbox", IMG: "img", NAV: "navigation",
    MAIN: "main", HEADER: "banner", FOOTER: "contentinfo", ASIDE: "complementary", FORM: "form",
    UL: "list", OL: "list", LI: "listitem", TABLE: "table", TR: "row", TD: "cell", TH: "columnheader",
    DIALOG: "dialog", SUMMARY: "button", OPTION: "option", P: "paragraph", LABEL: "label", IFRAME: "iframe",
  };
  const INPUTS = {
    checkbox: "checkbox", radio: "radio", range: "slider", button: "button", submit: "button",
    reset: "button", image: "button", number: "spinbutton", search: "searchbox", file: "button",
  };
  const CONTROLS = new Set(["link", "button", "combobox", "textbox", "checkbox", "radio", "slider",
    "spinbutton", "searchbox", "option", "tab", "menuitem", "switch", "treeitem"]);
  const role = (el) => {
    const r = el.getAttribute("role");
    if (r) return r.split(" ")[0];
    if (el.tagName === "INPUT") return INPUTS[el.type] || "textbox";
    if (/^H[1-6]$/.test(el.tagName)) return "heading";
    if (el.tagName === "A" && !el.hasAttribute("href")) return "";
    if (el.isContentEditable && !el.parentElement?.isContentEditable) return "textbox";
    return TAGS[el.tagName] || "";
  };
  const name = (el) => {
    const by = el.getAttribute("aria-labelledby");
    if (by) {
      const t = clean(by.split(/\s+/).map((i) => document.getElementById(i)?.textContent).join(" "));
      if (t) return t;
    }
    const direct = el.getAttribute("aria-label") || (el.labels?.length && el.labels[0].textContent) ||
      el.getAttribute("alt") || el.getAttribute("placeholder") || el.getAttribute("title");
    if (clean(direct)) return clean(direct);
    if (el.tagName === "INPUT" && ["button", "submit", "reset"].includes(el.type)) return el.value;
    return "";
  };

  const snapshot = (only) => {
    const out = [`- page: ${cut(clean(document.title), 200)} ${location.href}`];
    const walk = (node, depth) => {
      if (out.length > 3000) return;
      if (node.nodeType === 3) {
        const t = clean(node.nodeValue);
        if (t && !only) out.push("  ".repeat(depth) + `- text: ${cut(t, 300)}`);
        return;
      }
      if (node.nodeType !== 1 || ["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE"].includes(node.tagName)) return;
      if (node.getAttribute("aria-hidden") === "true") return;
      const style = getComputedStyle(node);
      if (style.display === "none") return;
      const r = role(node);
      const control = CONTROLS.has(r);
      let next = depth;
      let inline = false;
      if (r && style.visibility !== "hidden" && (!only || control)) {
        // Short leaf content reads better on the same line.
        const kids = clean(node.textContent);
        inline = node.tagName !== "SELECT" && (control || r === "heading" || !node.children.length);
        const label = name(node) || (inline ? kids : "");
        let line = "  ".repeat(depth) + `- ${r}`;
        if (label) line += ` "${cut(label, 200)}"`;
        if (r === "heading") line += ` [level=${node.getAttribute("aria-level") || node.tagName[1] || 2}]`;
        if (control || r === "heading" || r === "img" || r === "iframe") line += ` [ref=@${refOf(node)}]`;
        if (node.checked) line += " [checked]";
        if (node.disabled) line += " [disabled]";
        if (node === document.activeElement) line += " [focused]";
        if (["textbox", "searchbox", "spinbutton", "slider"].includes(r)) {
          const v = node.type === "password" ? (node.value ? "••••" : "") : node.value;
          if (v) line += ` value="${cut(clean(v), 200)}"`;
        }
        if (node.tagName === "SELECT") line += ` value="${clean(node.selectedOptions[0]?.textContent)}"`;
        out.push(line);
        next++;
      }
      if (node.tagName === "SELECT" || node.tagName === "TEXTAREA") return;
      if (inline && !node.querySelector("a,button,input,select,textarea,[role]")) return;
      for (const c of (node.shadowRoot || node).childNodes) walk(c, next);
    };
    if (document.body) walk(document.body, 0);
    return out.join("\n");
  };

  // Where to click: on screen, and actually hittable.
  const point = async (target) => {
    const el = find(target);
    el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    if (!visible(el)) throw new Error(`${target} is not visible`);
    if (el.disabled) throw new Error(`${target} is disabled`);
    // The first line box, because the middle of a wrapped link can miss it.
    const r = el.getClientRects()[0];
    const x = r.left + r.width / 2;
    const y = r.top + r.height / 2;
    const hit = el.getRootNode().elementFromPoint?.(x, y);
    if (hit && hit !== el && !el.contains(hit) && !hit.contains(el) && hit.closest("label")?.control !== el) {
      const d = hit.tagName.toLowerCase() + (hit.id ? "#" + hit.id : "");
      throw new Error(`${target} is covered by ${d}`);
    }
    return { x, y };
  };

  const editable = (target) => {
    const el = find(target);
    if (!("value" in el) && !el.isContentEditable) throw new Error(`${target} is not a text field`);
    if (el.disabled || el.readOnly) throw new Error(`${target} cannot be edited`);
    return el;
  };

  return {
    snapshot,
    point,
    clear: (t) => {
      const el = editable(t);
      el.focus();
      if (el.isContentEditable) {
        getSelection().selectAllChildren(el);
        document.execCommand("delete");
      } else {
        // The prototype setter is what frameworks that track values listen behind.
        const proto = el.tagName === "TEXTAREA" ? HTMLTextAreaElement : HTMLInputElement;
        Object.getOwnPropertyDescriptor(proto.prototype, "value").set.call(el, "");
        el.dispatchEvent(new Event("input", { bubbles: true }));
      }
      return true;
    },
    changed: (t) => find(t).dispatchEvent(new Event("change", { bubbles: true })),
    focus: (t) => (find(t).focus(), true),
    scroll_into_view: (t) => (find(t).scrollIntoView({ block: "center" }), true),
    select: (t, value) => {
      const el = find(t);
      if (el.tagName !== "SELECT") throw new Error(`${t} is not a dropdown`);
      const o = [...el.options].find((o) => o.value === value || clean(o.textContent) === value);
      if (!o) throw new Error(`no option "${value}"`);
      el.value = o.value;
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
      return true;
    },
    get: (what, t, attr) => {
      if (what === "count") return document.querySelectorAll(t).length;
      const el = find(t);
      switch (what) {
        case "text": return el.innerText ?? el.textContent;
        case "html": return el.innerHTML;
        case "value": return el.value ?? null;
        case "attr": return el.getAttribute(attr);
        case "box": { const r = el.getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height }; }
        case "styles": { const s = getComputedStyle(el); return attr ? s.getPropertyValue(attr) : Object.fromEntries([...s].map((k) => [k, s.getPropertyValue(k)])); }
        default: throw new Error(`unknown property ${what}`);
      }
    },
    is: (what, t) => {
      const el = find(t);
      switch (what) {
        case "visible": return visible(el);
        case "enabled": return !el.disabled;
        case "checked": return !!el.checked || el.getAttribute("aria-checked") === "true";
        default: throw new Error(`unknown state ${what}`);
      }
    },
    ready: async (p) => {
      if (p.load && document.readyState !== "complete") return false;
      if (p.selector) {
        const el = /^@?e\d+$/.test(p.selector) ? store.refs.get(p.selector.replace("@", ""))?.deref() : document.querySelector(p.selector);
        if (!el || !visible(el)) return false;
      }
      if (p.text && !document.body?.innerText.includes(p.text)) return false;
      if (p.url_contains && !location.href.includes(p.url_contains)) return false;
      if (p.function && !(await (0, eval)(p.function))) return false;
      return true;
    },
  };
})();
