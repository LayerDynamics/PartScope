import { remapNodes } from './remap';
import * as crypto from 'crypto';
import * as os from 'os';
import * as path from 'path';
import * as vscode from 'vscode';
import { CadDocument, stageUriToLocalPath } from './CadDocument';
import {
  clampDpr,
  clampViewportDim,
  isPlainObject,
  MsgType,
  NodeOpacity,
  RenderMode,
  SceneNodeMeta,
  SceneOpened,
  SceneUpdated,
  UpAxis,
  validateWebviewMessage,
  ViewportCreated,
} from './protocol';
import { readConfig, tessellationDeflection } from './settings';
import { SidecarClient } from './sidecar';

const OPEN_TIMEOUT_MS = 120_000;
const SNAPSHOT_TIMEOUT_MS = 60_000;

interface AttachedFile {
  fileId: number;
  uri: vscode.Uri;
  name: string;
  triCount: number;
  faceCount: number;
}

interface ActiveViewport {
  doc: CadDocument;
  webview: vscode.Webview;
  sceneId: number | null;
  viewportId: number | null;
  serverEpoch: number | null;
  frameDisp: vscode.Disposable | null;
  lastWidth: number;
  lastHeight: number;
  lastDpr: number;
  mode: RenderMode;
  showGrid: boolean;
  showConstruction: boolean;
  hiddenNodes: number[];
  nodeOpacity: NodeOpacity[];
  isolatedNodes: number[] | null;
  upAxis: UpAxis;
  attachedFiles: AttachedFile[];
  allNodes: SceneNodeMeta[];
  generation: number;
  disposed: boolean;
  lastBadge: string;
  lastTriCount: number;
  lastFaceCount: number;
}

function resolveInitialUpAxis(cfgUpAxis: 'auto' | 'z' | 'y'): UpAxis {
  return cfgUpAxis === 'y' ? 'y' : 'z';
}

function parseErrorPayload(payload: Buffer): string {
  const raw = payload.toString('utf8');
  try {
    const parsed: unknown = JSON.parse(raw);
    if (isPlainObject(parsed) && typeof parsed.message === 'string') {
      return parsed.message;
    }
  } catch {
    // Fall back to raw text.
  }
  return raw || 'Unknown sidecar error';
}

export class CadEditorProvider
  implements vscode.CustomReadonlyEditorProvider<CadDocument>, vscode.Disposable
{
  private readonly context: vscode.ExtensionContext;
  private readonly sidecar: SidecarClient;
  private readonly statusBar: vscode.StatusBarItem;
  private readonly active = new Set<ActiveViewport>();
  private lastFocused: ActiveViewport | null = null;
  private readonly disposables: vscode.Disposable[] = [];

  constructor(
    context: vscode.ExtensionContext,
    sidecar: SidecarClient,
    statusBar: vscode.StatusBarItem,
  ) {
    this.context = context;
    this.sidecar = sidecar;
    this.statusBar = statusBar;

    this.disposables.push(
      this.sidecar.onDidRestart.event(() => {
        for (const av of this.active) {
          if (!av.disposed) {
            void this.openIntoViewport(av, av.lastWidth, av.lastHeight, av.lastDpr);
          }
        }
      }),
      this.sidecar.onSidecarError.event((ev) => {
        if (ev.code === 'restart_limit') {
          void vscode.window.showErrorMessage(`PartScope: ${ev.message}`);
          for (const av of this.active) {
            if (!av.disposed) {
              av.webview.postMessage({ type: 'error', message: ev.message });
            }
          }
        } else if (this.lastFocused && !this.lastFocused.disposed) {
          this.lastFocused.webview.postMessage({ type: 'error', message: ev.message });
        }
      }),
      vscode.workspace.onDidChangeConfiguration((e) => {
        if (
          e.affectsConfiguration('partScope.showGrid') ||
          e.affectsConfiguration('partScope.interactiveScale') ||
          e.affectsConfiguration('partScope.upAxis') ||
          e.affectsConfiguration('partScope.units')
        ) {
          const cfg = readConfig();
          for (const av of this.active) {
            if (av.disposed || av.viewportId === null) {
              continue;
            }
            if (av.serverEpoch !== this.sidecar.getServerEpoch()) {
              continue;
            }
            if (e.affectsConfiguration('partScope.showGrid')) {
              av.showGrid = cfg.showGrid;
            }
            if (
              e.affectsConfiguration('partScope.showGrid') ||
              e.affectsConfiguration('partScope.interactiveScale')
            ) {
              this.sendRenderState(av, cfg.interactiveScale);
            }
            if (e.affectsConfiguration('partScope.upAxis')) {
              const axis = resolveInitialUpAxis(cfg.upAxis);
              av.upAxis = axis;
              this.sidecar.send(MsgType.CameraInput, {
                viewport_id: av.viewportId,
                action: { kind: 'set_up_axis', axis },
              });
            }
            if (
              e.affectsConfiguration('partScope.showGrid') ||
              e.affectsConfiguration('partScope.upAxis') ||
              e.affectsConfiguration('partScope.units')
            ) {
              av.webview.postMessage({
                type: 'ui_state',
                units: cfg.units,
                badge: av.lastBadge,
                show_grid: av.showGrid,
                up_axis: av.upAxis,
              });
            }
          }
          if (this.lastFocused && this.lastFocused.viewportId !== null) {
            this.updateStatusBar(this.lastFocused);
          }
        }
      }),
    );
  }

  private sendRenderState(av: ActiveViewport, interactiveScale?: number): void {
    if (av.viewportId === null || av.serverEpoch !== this.sidecar.getServerEpoch()) {
      return;
    }
    const scale = interactiveScale ?? readConfig().interactiveScale;
    this.sidecar.send(MsgType.SetRenderState, {
      viewport_id: av.viewportId,
      mode: av.mode,
      show_grid: av.showGrid,
      interactive_scale: scale,
      show_construction: av.showConstruction,
      hidden_nodes: av.hiddenNodes,
      node_opacity: av.nodeOpacity,
      isolated_nodes: av.isolatedNodes,
    });
  }

  private updateStatusBar(av: ActiveViewport): void {
    const units = readConfig().units;
    this.statusBar.text = `$(cube) ${av.lastBadge} | ${av.lastTriCount.toLocaleString()} tris | ${av.lastFaceCount} faces | ${units}`;
    this.statusBar.show();
  }

  private closeViewportResources(av: ActiveViewport): void {
    av.frameDisp?.dispose();
    av.frameDisp = null;
    const oldVpId = av.viewportId;
    const oldSceneId = av.sceneId;
    const oldEpoch = av.serverEpoch;
    av.viewportId = null;
    av.sceneId = null;
    av.serverEpoch = null;

    if (oldEpoch !== null && oldEpoch === this.sidecar.getServerEpoch()) {
      if (oldVpId !== null) {
        this.sidecar.send(MsgType.DestroyViewport, { viewport_id: oldVpId });
      }
      if (oldSceneId !== null) {
        this.sidecar.send(MsgType.Close, { scene_id: oldSceneId });
      }
    }
  }

  openCustomDocument(uri: vscode.Uri): CadDocument {
    return new CadDocument(uri, this.context);
  }

  async resolveCustomEditor(
    document: CadDocument,
    webviewPanel: vscode.WebviewPanel,
  ): Promise<void> {
    const webview = webviewPanel.webview;
    webview.options = {
      enableScripts: true,
      localResourceRoots: [vscode.Uri.joinPath(this.context.extensionUri, 'dist')],
    };

    const scriptUri = webview.asWebviewUri(
      vscode.Uri.joinPath(this.context.extensionUri, 'dist', 'webview.js'),
    );
    webview.html = this.buildHtml(webview, scriptUri);

    const cfg = readConfig();
    const av: ActiveViewport = {
      doc: document,
      webview,
      sceneId: null,
      viewportId: null,
      serverEpoch: null,
      frameDisp: null,
      lastWidth: 800,
      lastHeight: 600,
      lastDpr: 1,
      mode: 'edges',
      showGrid: cfg.showGrid,
      showConstruction: true,
      hiddenNodes: [],
      nodeOpacity: [],
      isolatedNodes: null,
      upAxis: resolveInitialUpAxis(cfg.upAxis),
      attachedFiles: [],
      allNodes: [],
      generation: 0,
      disposed: false,
      lastBadge: '',
      lastTriCount: 0,
      lastFaceCount: 0,
    };
    this.active.add(av);
    this.lastFocused = av;

    const reloadSub = document.onDidChangeOnDisk(() => {
      if (!av.disposed && av.generation > 0) {
        void this.openIntoViewport(av, av.lastWidth, av.lastHeight, av.lastDpr);
      }
    });

    const viewStateSub = webviewPanel.onDidChangeViewState((e) => {
      if (e.webviewPanel.active && !av.disposed) {
        this.lastFocused = av;
        if (av.lastBadge) {
          this.updateStatusBar(av);
        }
      }
    });

    const msgSub = webview.onDidReceiveMessage(async (rawMsg: unknown) => {
      if (av.disposed) {
        return;
      }
      const msg = validateWebviewMessage(rawMsg);
      if (!msg) {
        return;
      }
      if (msg.type === 'ready') {
        av.lastWidth = msg.width;
        av.lastHeight = msg.height;
        av.lastDpr = msg.dpr;
        if (msg.mode) {
          av.mode = msg.mode;
        }
        if (msg.show_grid !== undefined) {
          av.showGrid = msg.show_grid;
        }
        if (msg.up_axis) {
          av.upAxis = msg.up_axis;
        }
        await this.openIntoViewport(av, msg.width, msg.height, msg.dpr);
      } else if (msg.type === 'resize') {
        av.lastWidth = msg.width;
        av.lastHeight = msg.height;
        av.lastDpr = msg.dpr;
        if (av.viewportId !== null && av.serverEpoch === this.sidecar.getServerEpoch()) {
          this.sidecar.send(MsgType.ResizeViewport, {
            viewport_id: av.viewportId,
            width: msg.width,
            height: msg.height,
            dpr: msg.dpr,
          });
        }
      } else if (msg.type === 'camera') {
        if (msg.action.kind === 'set_up_axis') {
          av.upAxis = msg.action.axis;
        }
        if (av.viewportId !== null && av.serverEpoch === this.sidecar.getServerEpoch()) {
          this.sidecar.send(MsgType.CameraInput, {
            viewport_id: av.viewportId,
            action: msg.action,
          });
        }
      } else if (msg.type === 'render_state') {
        av.mode = msg.mode;
        if (msg.show_grid !== undefined) {
          av.showGrid = msg.show_grid;
        }
        if (msg.show_construction !== undefined) {
          av.showConstruction = msg.show_construction;
        }
        if (msg.hidden_nodes !== undefined) {
          av.hiddenNodes = msg.hidden_nodes;
        }
        if (msg.node_opacity !== undefined) {
          av.nodeOpacity = msg.node_opacity;
        }
        if (msg.isolated_nodes !== undefined) {
          av.isolatedNodes = msg.isolated_nodes;
        }
        this.sendRenderState(av);
      } else if (msg.type === 'frame_ack') {
        if (av.viewportId !== null && av.serverEpoch === this.sidecar.getServerEpoch()) {
          this.sidecar.send(MsgType.FrameAck, {
            viewport_id: av.viewportId,
            frame_seq: msg.frame_seq,
          });
        }
      } else if (msg.type === 'save_snapshot') {
        await this.saveSnapshotFromActive(av);
      } else if (msg.type === 'add_file') {
        await this.addFileToActive(av);
      } else if (msg.type === 'remove_file') {
        await this.removeFileFromActive(av, msg.file_id);
      }
    });

    const disposeSub = webviewPanel.onDidDispose(() => {
      av.disposed = true;
      av.generation += 1;
      reloadSub.dispose();
      viewStateSub.dispose();
      msgSub.dispose();
      disposeSub.dispose();
      this.closeViewportResources(av);
      this.active.delete(av);
      if (this.lastFocused === av) {
        this.lastFocused = this.active.values().next().value ?? null;
      }
      if (this.active.size === 0) {
        this.statusBar.hide();
      } else if (this.lastFocused?.lastBadge) {
        this.updateStatusBar(this.lastFocused);
      }
    });
  }

  async addFileToActive(target?: ActiveViewport): Promise<void> {
    const av = target ?? this.lastFocused;
    if (!av || av.disposed || av.sceneId === null || av.serverEpoch !== this.sidecar.getServerEpoch()) {
      void vscode.window.showWarningMessage('PartScope: Open a 3D model before adding files.');
      return;
    }
    const picked = await vscode.window.showOpenDialog({
      canSelectMany: false,
      title: 'PartScope: Add File to Scene',
      filters: {
        '3D / CAD Models': [
          'step', 'stp', 'iges', 'igs', 'brep', 'brp',
          'stl', 'obj', 'ply', '3mf', 'glb', 'gltf',
        ],
      },
    });
    const uri = picked?.[0];
    if (!uri) {
      return;
    }
    await this.attachUriToViewport(av, uri);
  }

  private async attachUriToViewport(
    av: ActiveViewport,
    uri: vscode.Uri,
    expectedGen?: number,
  ): Promise<void> {
    const startGen = expectedGen ?? av.generation;
    const startSceneId = av.sceneId;
    const startEpoch = av.serverEpoch;
    const isStale = () =>
      av.disposed ||
      av.generation !== startGen ||
      av.sceneId !== startSceneId ||
      av.serverEpoch !== startEpoch;

    if (isStale() || startSceneId === null || startEpoch !== this.sidecar.getServerEpoch()) {
      return;
    }
    try {
      const localPath = await stageUriToLocalPath(uri, this.context);
      if (isStale()) {
        return;
      }
      if (this.sidecar.isQuarantined(localPath)) {
        av.webview.postMessage({
          type: 'error',
          message: `File quarantined after repeated sidecar crashes: ${localPath}`,
        });
        return;
      }
      const cfg = readConfig();
      const defl = tessellationDeflection(cfg.tessellation);
      this.sidecar.trackActiveFile(localPath, true);
      let updPkt;
      try {
        updPkt = await this.sidecar.request(
          MsgType.AddFile,
          {
            scene_id: startSceneId,
            path: localPath,
            linear_deflection: defl.linear,
            angular_deflection: defl.angular,
          },
          OPEN_TIMEOUT_MS,
        );
      } finally {
        this.sidecar.trackActiveFile(localPath, false);
      }
      if (updPkt.msgType === MsgType.Error) {
        if (!isStale()) {
          const msg = parseErrorPayload(updPkt.payload);
          av.webview.postMessage({ type: 'error', message: `AddFile failed: ${msg}` });
        }
        return;
      }
      if (updPkt.msgType !== MsgType.SceneUpdated) {
        if (!isStale()) {
          av.webview.postMessage({
            type: 'error',
            message: `Unexpected response adding file (msgType=${updPkt.msgType})`,
          });
        }
        return;
      }
      const upd = JSON.parse(updPkt.payload.toString('utf8')) as SceneUpdated;
      if (isStale()) {
        if (startEpoch === this.sidecar.getServerEpoch()) {
          this.sidecar.send(MsgType.RemoveFile, {
            scene_id: startSceneId,
            file_id: upd.file_id,
          });
        }
        return;
      }
      const triCount = Math.max(0, upd.total_triangle_count - av.lastTriCount);
      const faceCount = Math.max(0, upd.total_face_count - av.lastFaceCount);
      const name = path.basename(uri.path || uri.fsPath);
      av.attachedFiles.push({ fileId: upd.file_id, uri, name, triCount, faceCount });
      av.allNodes = [...av.allNodes, ...upd.added_nodes];
      av.lastTriCount = upd.total_triangle_count;
      av.lastFaceCount = upd.total_face_count;
      this.updateStatusBar(av);

      av.webview.postMessage({
        type: 'scene_updated',
        nodes: av.allNodes,
        file_id: upd.file_id,
        hidden_nodes: av.hiddenNodes,
        node_opacity: av.nodeOpacity,
        isolated_nodes: av.isolatedNodes,
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (!isStale()) {
        av.webview.postMessage({ type: 'error', message: `AddFile failed: ${msg}` });
      }
    }
  }

  async removeFileFromActive(target?: ActiveViewport, fileIdArg?: number): Promise<void> {
    const av = target ?? this.lastFocused;
    if (!av || av.disposed || av.sceneId === null || av.serverEpoch !== this.sidecar.getServerEpoch()) {
      void vscode.window.showWarningMessage('PartScope: No active 3D scene.');
      return;
    }
    if (av.attachedFiles.length === 0) {
      void vscode.window.showInformationMessage(
        'PartScope: Only added files can be removed; close the tab to close the primary model.',
      );
      return;
    }
    let fileId = fileIdArg;
    if (fileId === undefined) {
      const items = av.attachedFiles.map((f) => ({
        label: f.name,
        description: `file_id=${f.fileId}`,
        fileId: f.fileId,
      }));
      const picked = await vscode.window.showQuickPick(items, {
        title: 'PartScope: Remove File from Scene',
        placeHolder: 'Select an added file to remove from the current scene',
      });
      if (!picked) {
        return;
      }
      fileId = picked.fileId;
    }
    if (fileId === 1 || !av.attachedFiles.some((f) => f.fileId === fileId)) {
      void vscode.window.showInformationMessage(
        'PartScope: Only added files can be removed; close the tab to close the primary model.',
      );
      return;
    }

    try {
      const res = await this.sidecar.request(MsgType.RemoveFile, {
        scene_id: av.sceneId,
        file_id: fileId,
      });
      if (res.msgType === MsgType.Error) {
        const msg = parseErrorPayload(res.payload);
        av.webview.postMessage({ type: 'error', message: `RemoveFile failed: ${msg}` });
        return;
      }
      if (res.msgType !== MsgType.Ack) {
        return;
      }
      const removedFile = av.attachedFiles.find((f) => f.fileId === fileId);
      const removedIds = new Set(
        av.allNodes.filter((n) => (n.file_id ?? 1) === fileId).map((n) => n.node_id),
      );
      av.attachedFiles = av.attachedFiles.filter((f) => f.fileId !== fileId);
      av.allNodes = av.allNodes.filter((n) => !removedIds.has(n.node_id));
      av.hiddenNodes = av.hiddenNodes.filter((id) => !removedIds.has(id));
      av.nodeOpacity = av.nodeOpacity.filter((item) => !removedIds.has(item.node_id));
      if (av.isolatedNodes) {
        const pruned = av.isolatedNodes.filter((id) => !removedIds.has(id));
        av.isolatedNodes = pruned.length > 0 ? pruned : null;
      }
      if (removedFile) {
        av.lastTriCount = Math.max(0, av.lastTriCount - removedFile.triCount);
        av.lastFaceCount = Math.max(0, av.lastFaceCount - removedFile.faceCount);
        this.updateStatusBar(av);
      }
      av.webview.postMessage({
        type: 'nodes_changed',
        nodes: av.allNodes,
        hidden_nodes: av.hiddenNodes,
        node_opacity: av.nodeOpacity,
        isolated_nodes: av.isolatedNodes,
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (!av.disposed) {
        av.webview.postMessage({ type: 'error', message: `RemoveFile failed: ${msg}` });
      }
    }
  }

  async saveSnapshotFromActive(target?: ActiveViewport): Promise<void> {
    const av = target ?? this.lastFocused;
    if (!av || av.disposed || av.viewportId === null) {
      void vscode.window.showWarningMessage('PartScope: No active 3D viewport.');
      return;
    }
    const defaultUri =
      av.doc.uri.scheme === 'file'
        ? vscode.Uri.file(
            path.join(
              path.dirname(av.doc.uri.fsPath),
              `${path.parse(av.doc.uri.fsPath).name}.png`,
            ),
          )
        : vscode.Uri.file(path.join(os.homedir(), 'snapshot.png'));

    const saveUri = await vscode.window.showSaveDialog({
      filters: { PNG: ['png'] },
      defaultUri,
    });
    if (!saveUri) {
      return;
    }
    if (saveUri.scheme !== 'file') {
      void vscode.window.showErrorMessage(
        'PartScope: Snapshots can only be saved to a local file path.',
      );
      return;
    }
    if (av.disposed || av.viewportId === null || av.serverEpoch !== this.sidecar.getServerEpoch()) {
      void vscode.window.showWarningMessage('PartScope: Viewport closed before snapshot could be saved.');
      return;
    }

    try {
      const res = await this.sidecar.request(
        MsgType.SaveSnapshot,
        {
          viewport_id: av.viewportId,
          width: 1920,
          height: 1080,
          path: saveUri.fsPath,
        },
        SNAPSHOT_TIMEOUT_MS,
      );
      if (res.msgType === MsgType.Error) {
        void vscode.window.showErrorMessage(
          `PartScope: Failed to save snapshot: ${parseErrorPayload(res.payload)}`,
        );
        return;
      }
      if (res.msgType !== MsgType.Ack) {
        void vscode.window.showErrorMessage(
          `PartScope: Unexpected snapshot response (msgType=${res.msgType}).`,
        );
        return;
      }
      void vscode.window.showInformationMessage(`Saved snapshot to ${saveUri.fsPath}`);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      void vscode.window.showErrorMessage(`PartScope: Failed to save snapshot: ${msg}`);
    }
  }

  private async openIntoViewport(
    av: ActiveViewport,
    width: number,
    height: number,
    dpr: number,
  ): Promise<void> {
    const w = clampViewportDim(width, av.lastWidth);
    const h = clampViewportDim(height, av.lastHeight);
    const clampedDpr = clampDpr(dpr, av.lastDpr);
    av.lastWidth = w;
    av.lastHeight = h;
    av.lastDpr = clampedDpr;

    const gen = ++av.generation;
    const isStale = () => av.disposed || av.generation !== gen;

    try {
      const localPath = await av.doc.resolveLocalPath();
      if (isStale()) {
        return;
      }
      if (this.sidecar.isQuarantined(localPath)) {
        av.webview.postMessage({
          type: 'error',
          message: `File quarantined after repeated sidecar crashes: ${localPath}`,
        });
        return;
      }

      const hello = await this.sidecar.ensureStarted();
      if (isStale()) {
        return;
      }
      const epoch = this.sidecar.getServerEpoch();
      const cfg = readConfig();
      const defl = tessellationDeflection(cfg.tessellation);

      let opened: SceneOpened;
      let vpCreated: ViewportCreated;
      this.sidecar.trackActiveFile(localPath, true);
      try {
        const openPkt = await this.sidecar.request(
          MsgType.Open,
          {
            path: localPath,
            linear_deflection: defl.linear,
            angular_deflection: defl.angular,
          },
          OPEN_TIMEOUT_MS,
        );
        if (openPkt.msgType === MsgType.Error) {
          if (!isStale()) {
            av.webview.postMessage({
              type: 'error',
              message: parseErrorPayload(openPkt.payload),
            });
          }
          return;
        }
        if (openPkt.msgType !== MsgType.SceneOpened) {
          if (!isStale()) {
            av.webview.postMessage({
              type: 'error',
              message: `Unexpected response opening file (msgType=${openPkt.msgType})`,
            });
          }
          return;
        }

        opened = JSON.parse(openPkt.payload.toString('utf8')) as SceneOpened;
        if (isStale()) {
          if (epoch === this.sidecar.getServerEpoch()) {
            this.sidecar.send(MsgType.Close, { scene_id: opened.scene_id });
          }
          return;
        }

        const vpPkt = await this.sidecar.request(MsgType.CreateViewport, {
          scene_id: opened.scene_id,
          width: w,
          height: h,
          dpr: clampedDpr,
        });
        if (vpPkt.msgType !== MsgType.ViewportCreated) {
          if (epoch === this.sidecar.getServerEpoch()) {
            this.sidecar.send(MsgType.Close, { scene_id: opened.scene_id });
          }
          if (!isStale()) {
            av.webview.postMessage({
              type: 'error',
              message: parseErrorPayload(vpPkt.payload),
            });
          }
          return;
        }

        vpCreated = JSON.parse(vpPkt.payload.toString('utf8')) as ViewportCreated;
        if (isStale()) {
          if (epoch === this.sidecar.getServerEpoch()) {
            this.sidecar.send(MsgType.DestroyViewport, { viewport_id: vpCreated.viewport_id });
            this.sidecar.send(MsgType.Close, { scene_id: opened.scene_id });
          }
          return;
        }
      } finally {
        this.sidecar.trackActiveFile(localPath, false);
      }

      // Close previous viewport/scene before committing the new IDs.
      this.closeViewportResources(av);

      const vpId = vpCreated.viewport_id;
      av.sceneId = opened.scene_id;
      av.viewportId = vpId;
      av.serverEpoch = epoch;
      const previousNodes = av.allNodes;
      const fileMap = new Map<number, number>([[1, 1]]);
      av.allNodes = opened.nodes ?? [];

      const badge = hello.is_software
        ? `SW (${hello.gpu_adapter})`
        : `GPU (${hello.gpu_adapter})`;
      av.lastBadge = badge;
      av.lastTriCount = opened.triangle_count;
      av.lastFaceCount = opened.face_count;
      this.updateStatusBar(av);

      // Post scene_info BEFORE attaching onFrame so the webview resets latestSeq
      // and active viewportId before frame_seq=1 is delivered.
      av.webview.postMessage({
        type: 'scene_info',
        badge,
        viewport_id: vpId,
        units: cfg.units,
        mode: av.mode,
        show_grid: av.showGrid,
        show_construction: av.showConstruction,
        hidden_nodes: av.hiddenNodes,
        node_opacity: av.nodeOpacity,
        isolated_nodes: av.isolatedNodes,
        up_axis: av.upAxis,
        scene: opened,
      });

      av.frameDisp = this.sidecar.onFrame(vpId, (meta, imageBytes) => {
        if (av.disposed || av.viewportId !== vpId) {
          return;
        }
        av.webview.postMessage({
          type: 'frame',
          meta,
          bytes: imageBytes,
        });
      });

      if (
        av.mode !== 'edges' ||
        av.showGrid !== true ||
        av.showConstruction !== true ||
        av.hiddenNodes.length > 0 ||
        av.nodeOpacity.length > 0 ||
        av.isolatedNodes !== null ||
        cfg.interactiveScale !== 0.75
      ) {
        this.sendRenderState(av, cfg.interactiveScale);
      }
      if (av.upAxis !== 'z') {
        this.sidecar.send(MsgType.CameraInput, {
          viewport_id: vpId,
          action: { kind: 'set_up_axis', axis: av.upAxis },
        });
      }

      // Re-attach previously added files after a sidecar restart or root reload.
      if (av.attachedFiles.length > 0) {
        const toReattach = [...av.attachedFiles];
        av.attachedFiles = [];
        for (const f of toReattach) {
          if (isStale()) {
            break;
          }
          const count = av.attachedFiles.length;
          await this.attachUriToViewport(av, f.uri, gen);
          const added = av.attachedFiles[count];
          if (added) fileMap.set(f.fileId, added.fileId);
        }
      }

      // IDs compact after removal. Match occurrences within each reattached file.
      if (!isStale() && previousNodes.length) {
        const ids = remapNodes(previousNodes, av.allNodes, fileMap);
        const mapped = (values: number[]) => values.flatMap(id => ids.get(id) ?? []);
        const nextHidden = mapped(av.hiddenNodes);
        const nextOpacity = av.nodeOpacity.flatMap(item => {
          const node_id = ids.get(item.node_id);
          return node_id === undefined ? [] : [{ ...item, node_id }];
        });
        const iso = mapped(av.isolatedNodes ?? []);
        const nextIso = iso.length ? iso : null;
        if (av.hiddenNodes.length || av.nodeOpacity.length || av.isolatedNodes) {
          av.hiddenNodes = nextHidden;
          av.nodeOpacity = nextOpacity;
          av.isolatedNodes = nextIso;
          this.sendRenderState(av, cfg.interactiveScale);
          av.webview.postMessage({
            type: 'nodes_changed',
            nodes: av.allNodes,
            hidden_nodes: av.hiddenNodes,
            node_opacity: av.nodeOpacity,
            isolated_nodes: av.isolatedNodes,
          });
        }
      }
    } catch (err) {
      if (!isStale()) {
        av.webview.postMessage({
          type: 'error',
          message: err instanceof Error ? err.message : String(err),
        });
      }
    }
  }

  private buildHtml(_webview: vscode.Webview, scriptUri: vscode.Uri): string {
    const nonce = crypto.randomBytes(16).toString('base64');
    return `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8" />
  <meta http-equiv="Content-Security-Policy"
    content="default-src 'none'; img-src blob:; style-src 'nonce-${nonce}'; script-src 'nonce-${nonce}';" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>PartScope</title>
  <style nonce="${nonce}">
    html, body { margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden;
      background: var(--vscode-editor-background, #1e1e1e);
      color: var(--vscode-editor-foreground, #d4d4d4);
      font-family: var(--vscode-font-family, system-ui, sans-serif); font-size: 12px; }
    #controls { position: fixed; inset: 8px 8px auto; z-index: 10; display: flex;
      flex-direction: column; align-items: flex-start; gap: 8px; max-height: calc(100% - 16px);
      pointer-events: none; }
    #controls > div { pointer-events: auto; max-width: 100%; box-sizing: border-box;
      min-height: 0; overflow: auto; overflow-wrap: anywhere; }
    #toolbar { flex: 0 1 auto; max-height: 45vh; display: flex; gap: 4px;
      flex-wrap: wrap; align-items: center; padding: 4px 6px; border-radius: 6px;
      background: var(--vscode-sideBar-background, rgba(30,30,30,0.88));
      border: 1px solid var(--vscode-widget-border, rgba(128,128,128,0.3)); }
    #toolbar button { background: transparent; color: inherit; border: 1px solid transparent;
      border-radius: 4px; padding: 3px 7px; cursor: pointer; font: inherit; }
    #toolbar button:hover { background: var(--vscode-toolbar-hoverBackground, rgba(128,128,128,0.2)); }
    #toolbar button.active { border-color: var(--vscode-focusBorder, #007fd4);
      background: var(--vscode-button-secondaryBackground, rgba(0,127,212,0.25)); }
    #badge { margin-left: 6px; opacity: 0.78; font-size: 11px; }
    #viewport { display: block; width: 100%; height: 100%; touch-action: none; outline: none; }
    #error { display: none; max-height: 25vh;
      padding: 8px 12px; border-radius: 4px; background: #5a1d1d; color: #f8d7da;
      border: 1px solid #be1100; white-space: pre-wrap; gap: 8px; align-items: flex-start;
      justify-content: space-between; z-index: 20; }
    #error.visible { display: flex; }
    #error-text { flex: 1 1 auto; }
    #error-close { background: transparent; color: inherit; border: 1px solid rgba(248,215,218,0.4);
      border-radius: 3px; cursor: pointer; padding: 1px 6px; font: inherit; flex: 0 0 auto; }
    #tree-drawer { display: none; flex: 0 1 auto;
      width: 268px;  overflow-y: auto; border-radius: 6px;
      padding: 6px; background: var(--vscode-sideBar-background, rgba(30,30,30,0.92));
      border: 1px solid var(--vscode-widget-border, rgba(128,128,128,0.35)); }
    #tree-drawer.open { display: block; }
    .tree-header { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; padding-bottom: 5px;
      margin-bottom: 5px; border-bottom: 1px solid var(--vscode-widget-border, rgba(128,128,128,0.25)); }
    .tree-title { font-weight: 600; flex: 1 1 auto; }
    .tree-header button, .tree-row button { background: transparent; color: inherit;
      border: 1px solid var(--vscode-widget-border, rgba(128,128,128,0.3));
      border-radius: 3px; padding: 1px 5px; cursor: pointer; font-size: 11px; }
    .tree-header button:hover, .tree-row button:hover {
      background: var(--vscode-toolbar-hoverBackground, rgba(128,128,128,0.2)); }
    .tree-header button.active, .tree-row button.active {
      border-color: var(--vscode-focusBorder, #007fd4);
      background: var(--vscode-button-secondaryBackground, rgba(0,127,212,0.25)); }
    .tree-list { display: flex; flex-direction: column; gap: 3px; }
    .tree-row { display: flex; flex-direction: column; gap: 2px; padding: 3px 4px; border-radius: 4px; }
    .tree-row:hover { background: var(--vscode-list-hoverBackground, rgba(128,128,128,0.14)); }
    .tree-row.child { padding-left: 16px; }
    .tree-row.hidden { opacity: 0.55; }
    .tree-row-top { display: flex; align-items: center; gap: 4px; }
    .tree-swatch { width: 9px; height: 9px; border-radius: 2px; flex: 0 0 auto;
      border: 1px solid rgba(255,255,255,0.25); }
    .tree-name { flex: 1 1 auto; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .tree-row-bottom { display: flex; align-items: center; gap: 6px; padding-left: 13px; }
    .tree-opacity { min-width: 0; flex: 1 1 auto; height: 12px; }
    .tree-op-label { font-size: 10px; opacity: 0.75; width: 32px; text-align: right; }
  </style>
</head>
<body>
  <div id="controls">
  <div id="toolbar"></div>
  <div id="error" role="alert"><span id="error-text"></span><button id="error-close" type="button" title="Dismiss error" aria-label="Dismiss error">&times;</button></div>
  <div id="tree-drawer" role="region" aria-label="Assembly tree"></div>
  </div>
  <canvas id="viewport" tabindex="0"></canvas>
  <script nonce="${nonce}" src="${scriptUri}"></script>
</body>
</html>`;
  }

  dispose(): void {
    for (const d of this.disposables) {
      d.dispose();
    }
    this.disposables.length = 0;
  }
}
