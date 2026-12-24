export type Node =
  | { type: "pane"; pane: string }
  | { type: "split"; id: string; row: boolean; ratio: number; a: Node; b: Node };

export interface Agent { kind: string; session_id: string; lifecycle: "running" | "idle" | "needsInput" }
export interface Subagent {
  id: string; name: string; kind: string; state: "running" | "done" | "stopped"; now: string; steps: string[];
  task: string; result: string; started: number; ended: number | null;
}
export interface Git { branch: string; dirty: boolean; pr: { number: number; state: string; url: string } | null }

export interface Surface {
  id: string; num: number; kind: "terminal" | "browser"; title: string; cwd: string; url: string;
  agent: Agent | null; subagents: Subagent[] | null; git: Git | null; ports: number[]; progress: number | null;
  loading: boolean; exited: number | null; unread: boolean;
}
export interface Pane { id: string; selected: string; minimized: boolean; surfaces: Surface[] }
export interface Status { key: string; value: string; icon: string | null; color: string | null }

export interface Workspace {
  id: string; ref: string; title: string; custom_title: string | null; description: string | null;
  color: string | null; pinned: boolean; current_directory: string; unread: number;
  latest_notification: string | null; progress: { value: number; label: string | null } | null;
  layout: Node; focused_pane: string; zoomed: boolean; status: Status[];
  log: { level: string; message: string } | null; panes: Pane[];
}
export interface Note {
  id: string; workspace_id: string; surface_id: string | null; title: string; subtitle: string;
  body: string; created_at: number; is_read: boolean; tab_title: string | null;
}
export interface Session {
  id: string; title: string; cwd: string; at: number; surface_id: string | null; lifecycle: Agent["lifecycle"] | null;
}
export interface Snapshot { sessions: Session[]; selected: string; workspaces: Workspace[]; notifications: Note[] }

export interface Config {
  terminal: {
    fontFamily: string; fontSize: number; lineHeight: number; agentMaxColumns: number; minimumContrast: number; scrollback: number; copyOnSelect: boolean;
    cursorStyle: "block" | "bar" | "underline"; cursorBlink: boolean; theme: Record<string, string>;
  };
  sidebar: { width: number; showPullRequests: boolean; showPorts: boolean };
  browser: { search: string; openLinksInApp: boolean };
  shortcuts: { bindings: Record<string, string> };
  commands: { name: string; command: string }[];
}
export interface ConfigReply { home: string; config: Config; path: string; error: string | null; shells: string[] }
