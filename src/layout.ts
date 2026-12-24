import type { Node } from "./types";

export interface Rect { x: number; y: number; w: number; h: number }
export interface Divider { id: string; row: boolean; rect: Rect; origin: number; size: number }

/** Pixel rectangles for every pane, with a 1px line between neighbours. */
export function place(root: Node, area: Rect): { panes: Map<string, Rect>; dividers: Divider[] } {
  const panes = new Map<string, Rect>();
  const dividers: Divider[] = [];
  const walk = (n: Node, r: Rect) => {
    if (n.type === "pane") {
      panes.set(n.pane, r);
      return;
    }
    if (n.row) {
      const w = Math.round((r.w - 1) * n.ratio);
      walk(n.a, { ...r, w });
      dividers.push({ id: n.id, row: true, origin: r.x, size: r.w, rect: { x: r.x + w, y: r.y, w: 1, h: r.h } });
      walk(n.b, { ...r, x: r.x + w + 1, w: r.w - w - 1 });
    } else {
      const h = Math.round((r.h - 1) * n.ratio);
      walk(n.a, { ...r, h });
      dividers.push({ id: n.id, row: false, origin: r.y, size: r.h, rect: { x: r.x, y: r.y + h, w: r.w, h: 1 } });
      walk(n.b, { ...r, y: r.y + h + 1, h: r.h - h - 1 });
    }
  };
  walk(root, area);
  return { panes, dividers };
}

export type Zone = "center" | "left" | "right" | "up" | "down";

/** Which part of a pane a dragged tab is over. */
export function zone(r: Rect, x: number, y: number): Zone {
  const fx = (x - r.x) / r.w;
  const fy = (y - r.y) / r.h;
  const d: [Zone, number][] = [["left", fx], ["right", 1 - fx], ["up", fy], ["down", 1 - fy]];
  d.sort((a, b) => a[1] - b[1]);
  return d[0][1] < 0.25 ? d[0][0] : "center";
}
