import { CanvasView, FrameMeta } from './canvas';
import { attachInput } from './input';
import {
  buildAssemblyTree,
  buildToolbar,
  NodeOpacityEntry,
  NodeVisibilityState,
  SceneNodeInfo,
  UiState,
} from './ui';

declare function acquireVsCodeApi(): {
  postMessage: (msg: unknown) => void;
  getState: () => UiState | undefined;
  setState: (s: UiState) => void;
};

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function toArrayBuffer(raw: unknown): ArrayBuffer | null {
  if (raw instanceof ArrayBuffer) {
    return raw;
  }
  if (ArrayBuffer.isView(raw)) {
    const view = new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength);
    const copy = new Uint8Array(view.byteLength);
    copy.set(view);
    return copy.buffer;
  }
  return null;
}

const vscode = acquireVsCodeApi();
const canvas = document.getElementById('viewport') as HTMLCanvasElement;
const toolbarEl = document.getElementById('toolbar') as HTMLElement;
const treeDrawerEl = document.getElementById('tree-drawer') as HTMLElement;
const errorEl = document.getElementById('error') as HTMLElement;
const errorTextEl = document.getElementById('error-text') as HTMLElement;
const errorCloseBtn = document.getElementById('error-close') as HTMLButtonElement | null;

const persisted = vscode.getState();
const persistedMode =
  persisted?.mode === 'shaded' ||
  persisted?.mode === 'edges' ||
  persisted?.mode === 'wireframe' ||
  persisted?.mode === 'xray'
    ? persisted.mode
    : undefined;
const persistedShowGrid =
  typeof persisted?.showGrid === 'boolean' ? persisted.showGrid : undefined;
const persistedUpAxis =
  persisted?.upAxis === 'y' || persisted?.upAxis === 'z' ? persisted.upAxis : undefined;

const state: UiState = {
  mode: persistedMode ?? 'edges',
  showGrid: persistedShowGrid ?? true,
  ortho: typeof persisted?.ortho === 'boolean' ? persisted.ortho : false,
  upAxis: persistedUpAxis ?? 'z',
};

const showError = (text: string) => {
  errorTextEl.textContent = text;
  errorEl.classList.add('visible');
};

const hideError = () => {
  errorEl.classList.remove('visible');
  errorTextEl.textContent = '';
};

errorCloseBtn?.addEventListener('click', () => {
  hideError();
});

let nodeState: NodeVisibilityState = {
  showConstruction: true,
  hiddenNodes: [],
  nodeOpacity: [],
  isolatedNodes: null,
};

const postFullRenderState = () => {
  vscode.postMessage({
    type: 'render_state',
    mode: state.mode,
    show_grid: state.showGrid,
    show_construction: nodeState.showConstruction,
    hidden_nodes: nodeState.hiddenNodes,
    node_opacity: nodeState.nodeOpacity,
    isolated_nodes: nodeState.isolatedNodes,
  });
};

const toolbar = buildToolbar(toolbarEl, state, {
  onRenderState: (s) => {
    vscode.setState(s);
    postFullRenderState();
  },
  onCamera: (action) => {
    if (action.kind === 'set_projection' || action.kind === 'set_up_axis') {
      vscode.setState(state);
    }
    vscode.postMessage({ type: 'camera', action });
  },
  onSnapshot: () => vscode.postMessage({ type: 'save_snapshot' }),
  onToggleTree: () => tree.setOpen(!tree.isOpen()),
});

const tree = buildAssemblyTree(treeDrawerEl, {
  onNodeStateChange: (ns) => {
    nodeState = ns;
    postFullRenderState();
  },
  onAddFile: () => vscode.postMessage({ type: 'add_file' }),
  onRemoveFile: (fileId) => vscode.postMessage({ type: 'remove_file', file_id: fileId }),
  onOpenChanged: (open) => toolbar.setTreeActive(open),
});

function parseNodeStateFromMsg(msg: Record<string, unknown>): NodeVisibilityState {
  const hidden = Array.isArray(msg.hidden_nodes)
    ? msg.hidden_nodes.filter((v): v is number => typeof v === 'number')
    : nodeState.hiddenNodes;
  const opacity = Array.isArray(msg.node_opacity)
    ? msg.node_opacity.filter(
        (v): v is NodeOpacityEntry =>
          isRecord(v) && typeof v.node_id === 'number' && typeof v.opacity === 'number',
      )
    : nodeState.nodeOpacity;
  const isolated =
    msg.isolated_nodes === null
      ? null
      : Array.isArray(msg.isolated_nodes)
        ? msg.isolated_nodes.filter((v): v is number => typeof v === 'number')
        : nodeState.isolatedNodes;
  const showConstruction =
    typeof msg.show_construction === 'boolean'
      ? msg.show_construction
      : nodeState.showConstruction;
  return {
    showConstruction,
    hiddenNodes: hidden,
    nodeOpacity: opacity,
    isolatedNodes: isolated,
  };
}

const view = new CanvasView(
  canvas,
  (frameSeq) => vscode.postMessage({ type: 'frame_ack', frame_seq: frameSeq }),
  (width, height, dpr) => vscode.postMessage({ type: 'resize', width, height, dpr }),
);

attachInput(canvas, (action) => vscode.postMessage({ type: 'camera', action }));

let activeViewportId: number | null = null;

window.addEventListener('message', (event) => {
  const msg = event.data;
  if (!isRecord(msg) || typeof msg.type !== 'string') {
    return;
  }
  if (msg.type === 'frame') {
    if (!isRecord(msg.meta)) {
      return;
    }
    const meta = msg.meta as unknown as FrameMeta;
    if (typeof meta.frame_seq !== 'number' || typeof meta.viewport_id !== 'number') {
      return;
    }
    // Ignore stale queued frames from a previous viewport so they cannot overwrite
    // the canvas or dismiss an active reload error banner.
    if (activeViewportId !== null && meta.viewport_id !== activeViewportId) {
      return;
    }
    const buf = toArrayBuffer(msg.bytes);
    if (!buf) {
      return;
    }
    hideError();
    void view.drawFrame(meta, buf);
  } else if (msg.type === 'scene_info') {
    view.resetEpoch();
    activeViewportId = typeof msg.viewport_id === 'number' ? msg.viewport_id : null;
    hideError();
    const sync: Partial<UiState> = {};
    if (
      msg.mode === 'shaded' ||
      msg.mode === 'edges' ||
      msg.mode === 'wireframe' ||
      msg.mode === 'xray'
    ) {
      sync.mode = msg.mode;
    }
    if (typeof msg.show_grid === 'boolean') {
      sync.showGrid = msg.show_grid;
    }
    if (msg.up_axis === 'z' || msg.up_axis === 'y') {
      sync.upAxis = msg.up_axis;
    }
    toolbar.syncState(sync);
    const badge = String(msg.badge ?? 'Ready');
    if (typeof msg.units === 'string') tree.setUnits(msg.units);
    const units = typeof msg.units === 'string' ? ` [${msg.units}]` : '';
    toolbar.setBadge(`${badge}${units}`);

    nodeState = parseNodeStateFromMsg(msg);
    tree.setNodeState(nodeState);
    if (isRecord(msg.scene) && Array.isArray(msg.scene.nodes)) {
      const nodes = msg.scene.nodes as SceneNodeInfo[];
      tree.setNodes(nodes);
      if (nodes.length > 1) {
        tree.setOpen(true);
      }
    }
  } else if (msg.type === 'scene_updated' || msg.type === 'nodes_changed') {
    nodeState = parseNodeStateFromMsg(msg);
    tree.setNodeState(nodeState);
    if (Array.isArray(msg.nodes)) {
      const nodes = msg.nodes as SceneNodeInfo[];
      tree.setNodes(nodes);
      if (msg.type === 'scene_updated' && nodes.length > 1) {
        tree.setOpen(true);
      }
    }
  } else if (msg.type === 'ui_state') {
    if (typeof msg.units === 'string') {
      tree.setUnits(msg.units);
      if (typeof msg.badge === 'string') toolbar.setBadge(msg.badge + ' [' + msg.units + ']');
    }
    const sync: Partial<UiState> = {};
    if (
      msg.mode === 'shaded' ||
      msg.mode === 'edges' ||
      msg.mode === 'wireframe' ||
      msg.mode === 'xray'
    ) {
      sync.mode = msg.mode;
    }
    if (typeof msg.show_grid === 'boolean') {
      sync.showGrid = msg.show_grid;
    }
    if (msg.up_axis === 'z' || msg.up_axis === 'y') {
      sync.upAxis = msg.up_axis;
    }
    toolbar.syncState(sync);
  } else if (msg.type === 'error') {
    showError(String(msg.message ?? 'Unknown error'));
  }
});

const readyMsg: Record<string, unknown> = {
  type: 'ready',
  width: canvas.clientWidth || 800,
  height: canvas.clientHeight || 600,
  dpr: window.devicePixelRatio || 1,
};
if (persistedMode !== undefined) {
  readyMsg.mode = persistedMode;
}
if (persistedShowGrid !== undefined) {
  readyMsg.show_grid = persistedShowGrid;
}
if (persistedUpAxis !== undefined) {
  readyMsg.up_axis = persistedUpAxis;
}
vscode.postMessage(readyMsg);
