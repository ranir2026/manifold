import { Channel, invoke } from "@tauri-apps/api/core";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import type { Config } from "./types";

export const THEME: Record<string, string> = {
  background: "#1e1e1e", foreground: "#d6d6d6", cursor: "#d6d6d6", selectionBackground: "#3f638b",
  black: "#1e1e1e", red: "#f0716a", green: "#8fc76b", yellow: "#e0b354", blue: "#6ba7f5",
  magenta: "#c58ae6", cyan: "#5fc4c9", white: "#cfcfcf", brightBlack: "#7d7d7d", brightRed: "#ff8f88",
  brightGreen: "#a9dd86", brightYellow: "#f2cb78", brightBlue: "#8fbfff", brightMagenta: "#d9a8f5",
  brightCyan: "#82dde1", brightWhite: "#ffffff",
};

/** Columns for a terminal with an agent in it; a limit too small to use is ignored. */
export const agentColumns = (fits: number, max: number) => (max >= 40 ? Math.min(fits, max) : fits);

const bytes = (b64: string) => Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));

export interface Hooks {
  onKey(e: KeyboardEvent): boolean;
  onLink(url: string, event: MouseEvent): void;
  onFocus(surface: string): void;
}

/** One terminal view. It outlives moves between panes, so history and selection survive them. */
export class Term {
  readonly el = document.createElement("div");
  readonly xt: Terminal;
  readonly search = new SearchAddon();
  private fit = new FitAddon();
  private gl: WebglAddon | null = null;
  private attachId = 0;
  private generation = 0;
  private shown = false;
  private disposed = false;
  private unacked = 0;
  private agent = false;

  constructor(readonly surface: string, private cfg: Config, hooks: Hooks) {
    this.el.className = "term";
    this.xt = new Terminal({
      allowProposedApi: true, scrollback: cfg.terminal.scrollback, macOptionIsMeta: true,
      rightClickSelectsWord: false,
      // The console host redraws after a resize; reflowing here as well would double lines.
      windowsPty: { backend: "conpty", buildNumber: 26100 },
      linkHandler: { activate: (e, url) => hooks.onLink(url, e) },
    });
    this.applyConfig(cfg);
    this.xt.loadAddon(this.fit);
    this.xt.loadAddon(this.search);
    this.xt.loadAddon(new Unicode11Addon());
    this.xt.loadAddon(new WebLinksAddon((e, url) => hooks.onLink(url, e)));
    this.xt.unicode.activeVersion = "11";
    this.xt.open(this.el);
    this.xt.attachCustomKeyEventHandler((e) => hooks.onKey(e));
    this.xt.textarea?.addEventListener("focus", () => hooks.onFocus(surface));
    this.xt.onData((data) => void invoke("input", { surface, data }).catch(() => {}));
    this.xt.onResize(({ cols, rows }) => void invoke("resize", { surface, cols, rows }).catch(() => {}));
    this.xt.onSelectionChange(() => {
      if (this.cfg.terminal.copyOnSelect && this.xt.hasSelection()) void navigator.clipboard.writeText(this.xt.getSelection());
    });
    void this.attach();
  }

  applyConfig(cfg: Config) {
    this.cfg = cfg;
    const t = cfg.terminal;
    Object.assign(this.xt.options, {
      fontFamily: t.fontFamily, fontSize: t.fontSize, fontWeightBold: 600,
      // xterm throws on a line height under 1.
      lineHeight: Math.min(3, Math.max(1, t.lineHeight || 1)), minimumContrastRatio: Math.min(21, Math.max(1, t.minimumContrast || 1)),
      cursorStyle: t.cursorStyle, cursorBlink: t.cursorBlink,
      theme: { ...THEME, ...t.theme },
    });
    if (this.shown) this.refit();
  }

  async attach() {
    const gen = ++this.generation;
    let early: Uint8Array[] | null = [];
    const channel = new Channel<ArrayBuffer | number[]>();
    channel.onmessage = (m) => {
      if (gen !== this.generation) return;
      const data = m instanceof ArrayBuffer ? new Uint8Array(m) : Uint8Array.from(m);
      if (early) early.push(data);
      else this.write(data);
    };
    try {
      const r = await invoke<{ cols: number; rows: number; attach_id: number; data: string }>("attach", { surface: this.surface, channel });
      if (gen !== this.generation) return;
      this.attachId = r.attach_id;
      this.xt.reset();
      // The replay was drawn for this size; fit afterwards.
      this.xt.resize(r.cols, r.rows);
      this.xt.write(bytes(r.data), () => this.shown && this.refit());
      const queued = early;
      early = null;
      queued.forEach((d) => this.write(d));
    } catch {
      // Not running: the exit card is shown instead.
    }
  }

  private write(data: Uint8Array) {
    this.xt.write(data, () => {
      this.unacked += data.length;
      if (this.unacked > 128 * 1024) {
        void invoke("ack", { surface: this.surface, bytes: this.unacked }).catch(() => {});
        this.unacked = 0;
      }
    });
  }

  show() {
    if (!this.shown) {
      this.shown = true;
      // Browsers allow about 16 WebGL contexts, so only visible terminals hold one.
      try {
        this.gl = new WebglAddon();
        this.gl.onContextLoss(() => this.dropGl());
        this.xt.loadAddon(this.gl);
      } catch {
        this.gl = null;
      }
    }
    this.refit();
  }

  hide() {
    if (!this.shown) return;
    this.shown = false;
    this.dropGl();
  }

  private dropGl() {
    this.gl?.dispose();
    this.gl = null;
  }

  /** Long lines are hard to follow back to the start, so prose from an agent gets a shorter measure. */
  setAgent(on: boolean) {
    if (on === this.agent) return;
    this.agent = on;
    if (this.shown) this.refit();
  }

  refit() {
    if (this.disposed || this.el.clientWidth < 20 || this.el.clientHeight < 20) return;
    const d = this.fit.proposeDimensions();
    if (d && this.agent) d.cols = agentColumns(d.cols, this.cfg.terminal.agentMaxColumns);
    if (d && d.cols > 1 && d.rows > 0 && (d.cols !== this.xt.cols || d.rows !== this.xt.rows)) this.xt.resize(d.cols, d.rows);
  }

  dispose() {
    this.disposed = true;
    this.generation++;
    this.dropGl();
    void invoke("detach", { surface: this.surface, attachId: this.attachId }).catch(() => {});
    this.xt.dispose();
    this.el.remove();
  }
}
