export interface SceneNodeInfo {
  node_id: number;
  parent_id: number | null;
  file_id?: number;
  name: string;
  color?: [number, number, number, number] | null;
  is_construction: boolean;
  properties?: {
    area_mm2: number;
    volume_mm3: number | null;
    center_mm: [number, number, number] | null;
  };
}

export interface NodeOpacityEntry {
  node_id: number;
  opacity: number;
}

export interface NodeVisibilityState {
  showConstruction: boolean;
  hiddenNodes: number[];
  nodeOpacity: NodeOpacityEntry[];
  isolatedNodes: number[] | null;
}

export interface UiState {
  mode: 'shaded' | 'edges' | 'wireframe' | 'xray';
  showGrid: boolean;
  ortho: boolean;
  upAxis: 'z' | 'y';
}

export function buildToolbar(
  root: HTMLElement,
  state: UiState,
  callbacks: {
    onRenderState: (s: UiState) => void;
    onCamera: (action: Record<string, unknown>) => void;
    onSnapshot: () => void;
    onToggleTree: () => void;
  },
): {
  setBadge: (text: string) => void;
  setTreeActive: (open: boolean) => void;
  syncState: (partial: Partial<UiState>) => void;
} {
  const mk = (label: string, title: string, onClick: () => void, toggle = false) => {
    const b = document.createElement('button');
    b.type = 'button';
    b.textContent = label;
    b.title = title;
    if (toggle) {
      b.setAttribute('aria-pressed', 'false');
    }
    b.addEventListener('click', onClick);
    root.appendChild(b);
    return b;
  };

  const modeBtns: Record<UiState['mode'], HTMLButtonElement> = {
    shaded: mk('Shaded', 'Shaded rendering mode', () => applyMode('shaded', true), true),
    edges: mk('Edges', 'Shaded with feature edges', () => applyMode('edges', true), true),
    wireframe: mk('Wire', 'Wireframe rendering mode', () => applyMode('wireframe', true), true),
    xray: mk('X-Ray', 'Translucent X-Ray rendering mode', () => applyMode('xray', true), true),
  };

  const applyMode = (m: UiState['mode'], notify: boolean) => {
    state.mode = m;
    for (const [k, btn] of Object.entries(modeBtns)) {
      const active = k === m;
      btn.classList.toggle('active', active);
      btn.setAttribute('aria-pressed', active ? 'true' : 'false');
    }
    if (notify) {
      callbacks.onRenderState(state);
    }
  };
  // Initialize active mode UI without firing onRenderState synchronously before `ready`.
  applyMode(state.mode, false);

  const gridBtn = mk(
    'Grid',
    'Toggle ground grid',
    () => {
      state.showGrid = !state.showGrid;
      gridBtn.classList.toggle('active', state.showGrid);
      gridBtn.setAttribute('aria-pressed', state.showGrid ? 'true' : 'false');
      callbacks.onRenderState(state);
    },
    true,
  );
  gridBtn.classList.toggle('active', state.showGrid);
  gridBtn.setAttribute('aria-pressed', state.showGrid ? 'true' : 'false');

  mk('Fit', 'Fit model to view (F)', () => callbacks.onCamera({ kind: 'fit' }));
  mk('Iso', 'Isometric view (1)', () => callbacks.onCamera({ kind: 'preset', view: 'iso' }));
  mk('X', 'Right view (3)', () => callbacks.onCamera({ kind: 'preset', view: 'right' }));
  mk('Y', 'Front view (2)', () => callbacks.onCamera({ kind: 'preset', view: 'front' }));
  mk('Z', 'Top view (4)', () => callbacks.onCamera({ kind: 'preset', view: 'top' }));

  const syncProjBtn = (btn: HTMLButtonElement) => {
    btn.textContent = state.ortho ? 'Ortho' : 'Persp';
    btn.classList.toggle('active', state.ortho);
    btn.setAttribute('aria-pressed', state.ortho ? 'true' : 'false');
  };
  const projBtn = mk(
    'Persp',
    'Toggle perspective / orthographic projection',
    () => {
      state.ortho = !state.ortho;
      syncProjBtn(projBtn);
      callbacks.onCamera({ kind: 'set_projection', ortho: state.ortho });
    },
    true,
  );
  syncProjBtn(projBtn);

  const syncUpBtn = (btn: HTMLButtonElement) => {
    btn.textContent = state.upAxis === 'z' ? 'Z-up' : 'Y-up';
    btn.setAttribute('aria-pressed', state.upAxis === 'y' ? 'true' : 'false');
  };
  const upBtn = mk(
    'Z-up',
    'Toggle Z-up / Y-up coordinate axis',
    () => {
      state.upAxis = state.upAxis === 'z' ? 'y' : 'z';
      syncUpBtn(upBtn);
      callbacks.onCamera({ kind: 'set_up_axis', axis: state.upAxis });
    },
    true,
  );
  syncUpBtn(upBtn);

  const treeBtn = mk('Tree', 'Toggle assembly tree panel', () => callbacks.onToggleTree(), true);

  mk('PNG', 'Save 1920x1080 PNG snapshot', () => callbacks.onSnapshot());

  const badge = document.createElement('span');
  badge.id = 'badge';
  badge.textContent = 'Initializing…';
  root.appendChild(badge);

  return {
    setBadge: (text: string) => {
      badge.textContent = text;
    },
    setTreeActive: (open: boolean) => {
      treeBtn.classList.toggle('active', open);
      treeBtn.setAttribute('aria-pressed', open ? 'true' : 'false');
    },
    syncState: (partial: Partial<UiState>) => {
      if (partial.mode !== undefined) {
        applyMode(partial.mode, false);
      }
      if (partial.showGrid !== undefined) {
        state.showGrid = partial.showGrid;
        gridBtn.classList.toggle('active', state.showGrid);
        gridBtn.setAttribute('aria-pressed', state.showGrid ? 'true' : 'false');
      }
      if (partial.ortho !== undefined) {
        state.ortho = partial.ortho;
        syncProjBtn(projBtn);
      }
      if (partial.upAxis !== undefined) {
        state.upAxis = partial.upAxis;
        syncUpBtn(upBtn);
      }
    },
  };
}

export function formatProperties(p: NonNullable<SceneNodeInfo['properties']>, units: string): string[] {
  const scale = units === 'inch' ? 25.4 : 1;
  const unit = units === 'inch' ? 'in' : 'mm';
  const format = (value: number) => Number(value.toPrecision(6)).toString();
  const lines = [`Surface ≈ ${format(p.area_mm2 / scale ** 2)} ${unit}²`];
  if (p.volume_mm3 !== null && p.center_mm !== null) {
    lines.push(`Volume ≈ ${format(p.volume_mm3 / scale ** 3)} ${unit}³`);
    lines.push(`Center of mass ≈ (${p.center_mm.map(v => format(v / scale)).join(', ')}) ${unit}`);
  } else {
    lines.push('Solid volume unavailable');
  }
  return lines;
}

export function buildAssemblyTree(
  root: HTMLElement,
  callbacks: {
    onNodeStateChange: (ns: NodeVisibilityState) => void;
    onAddFile: () => void;
    onRemoveFile: (fileId: number) => void;
    onOpenChanged: (open: boolean) => void;
  },
): {
  setUnits: (units: string) => void;
  setNodes: (nodes: SceneNodeInfo[]) => void;
  setNodeState: (ns: NodeVisibilityState) => void;
  setOpen: (open: boolean) => void;
  isOpen: () => boolean;
} {
  let units = 'mm';
  let nodes: SceneNodeInfo[] = [];
  let open = false;
  let showConstruction = true;
  const hidden = new Set<number>();
  const opacityMap = new Map<number, number>();
  let isolated: Set<number> | null = null;

  const snapshotState = (): NodeVisibilityState => ({
    showConstruction,
    hiddenNodes: Array.from(hidden),
    nodeOpacity: Array.from(opacityMap.entries()).map(([node_id, opacity]) => ({
      node_id,
      opacity,
    })),
    isolatedNodes: isolated ? Array.from(isolated) : null,
  });

  const targetIdsFor = (nodeId: number): number[] => {
    const children = nodes.filter((n) => n.parent_id === nodeId).map((n) => n.node_id);
    return children.length > 0 ? children : [nodeId];
  };

  const leafIds = (): number[] => {
    const parentIds = new Set(nodes.map((n) => n.parent_id).filter((p): p is number => p !== null));
    return nodes.filter((n) => !parentIds.has(n.node_id)).map((n) => n.node_id);
  };

  const render = () => {
    root.classList.toggle('open', open);
    while (root.firstChild) {
      root.removeChild(root.firstChild);
    }

    const header = document.createElement('div');
    header.className = 'tree-header';
    const title = document.createElement('span');
    title.className = 'tree-title';
    title.textContent = 'Assembly';
    header.appendChild(title);

    const addBtn = document.createElement('button');
    addBtn.type = 'button';
    addBtn.textContent = '+ Add';
    addBtn.title = 'Add CAD or mesh file to scene';
    addBtn.addEventListener('click', () => callbacks.onAddFile());
    header.appendChild(addBtn);

    const showAllBtn = document.createElement('button');
    showAllBtn.type = 'button';
    showAllBtn.textContent = 'Show All';
    showAllBtn.title = 'Clear hide, isolate, and opacity overrides';
    showAllBtn.addEventListener('click', () => {
      hidden.clear();
      opacityMap.clear();
      isolated = null;
      showConstruction = true;
      render();
      callbacks.onNodeStateChange(snapshotState());
    });
    header.appendChild(showAllBtn);

    if (nodes.some((n) => n.is_construction)) {
      const datumBtn = document.createElement('button');
      datumBtn.type = 'button';
      datumBtn.textContent = 'Datum';
      datumBtn.title = 'Toggle construction geometry';
      datumBtn.classList.toggle('active', showConstruction);
      datumBtn.setAttribute('aria-pressed', showConstruction ? 'true' : 'false');
      datumBtn.addEventListener('click', () => {
        showConstruction = !showConstruction;
        render();
        callbacks.onNodeStateChange(snapshotState());
      });
      header.appendChild(datumBtn);
    }
    root.appendChild(header);

    const list = document.createElement('div');
    list.className = 'tree-list';
    const fileIds = Array.from(new Set(nodes.map((n) => n.file_id ?? 1)));

    const sorted: Array<{ node: SceneNodeInfo; isChild: boolean }> = [];
    for (const n of nodes.filter((x) => x.parent_id === null)) {
      sorted.push({ node: n, isChild: false });
      for (const ch of nodes.filter((x) => x.parent_id === n.node_id)) {
        sorted.push({ node: ch, isChild: true });
      }
    }
    // Include any orphan nodes safely.
    for (const n of nodes) {
      if (!sorted.some((item) => item.node.node_id === n.node_id)) {
        sorted.push({ node: n, isChild: false });
      }
    }

    const sliderRefs = new Map<number, { slider: HTMLInputElement; label: HTMLSpanElement }>();

    for (const { node, isChild } of sorted) {
      const targets = targetIdsFor(node.node_id);
      const isHidden = isolated
        ? targets.every((id) => !isolated!.has(id))
        : targets.every((id) => hidden.has(id));
      const isIso = isolated !== null && targets.every((id) => isolated!.has(id));
      const curOp =
        targets.length > 0 ? (opacityMap.get(targets[0]) ?? 1.0) : 1.0;

      const row = document.createElement('div');
      row.className = `tree-row${isChild ? ' child' : ''}${isHidden ? ' hidden' : ''}`;

      const top = document.createElement('div');
      top.className = 'tree-row-top';

      const swatch = document.createElement('span');
      swatch.className = 'tree-swatch';
      if (node.color && node.color.length >= 3) {
        swatch.style.backgroundColor = `rgb(${node.color[0]}, ${node.color[1]}, ${node.color[2]})`;
      } else {
        swatch.style.backgroundColor = '#8fa4ba';
      }
      top.appendChild(swatch);

      const nameEl = document.createElement('span');
      nameEl.className = 'tree-name';
      nameEl.textContent = node.name;
      nameEl.title = node.name;
      top.appendChild(nameEl);

      const visBtn = document.createElement('button');
      visBtn.type = 'button';
      visBtn.textContent = isHidden ? 'Show' : 'Hide';
      visBtn.title = isHidden ? 'Show node' : 'Hide node';
      visBtn.setAttribute('aria-pressed', isHidden ? 'true' : 'false');
      visBtn.addEventListener('click', () => {
        if (isolated !== null) {
          const allLeaves = leafIds();
          if (isHidden) {
            for (const id of targets) {
              isolated.add(id);
            }
            if (allLeaves.length > 0 && allLeaves.every((id) => isolated!.has(id))) {
              isolated = null;
              hidden.clear();
            }
          } else {
            for (const id of targets) {
              isolated.delete(id);
            }
            if (isolated.size === 0) {
              isolated = null;
              hidden.clear();
              for (const id of allLeaves) {
                hidden.add(id);
              }
            }
          }
        } else if (isHidden) {
          for (const id of targets) {
            hidden.delete(id);
          }
        } else {
          for (const id of targets) {
            hidden.add(id);
          }
        }
        render();
        callbacks.onNodeStateChange(snapshotState());
      });
      top.appendChild(visBtn);

      const isoBtn = document.createElement('button');
      isoBtn.type = 'button';
      isoBtn.textContent = 'Iso';
      isoBtn.title = isIso ? 'Clear isolate' : 'Isolate node';
      isoBtn.classList.toggle('active', isIso);
      isoBtn.setAttribute('aria-pressed', isIso ? 'true' : 'false');
      isoBtn.addEventListener('click', () => {
        if (isIso) {
          isolated = null;
        } else {
          isolated = new Set(targets);
        }
        render();
        callbacks.onNodeStateChange(snapshotState());
      });
      top.appendChild(isoBtn);

      if (!isChild && fileIds.length > 1 && (node.file_id ?? 1) !== 1) {
        const fid = node.file_id ?? 1;
        const rmBtn = document.createElement('button');
        rmBtn.type = 'button';
        rmBtn.textContent = '×';
        rmBtn.title = 'Remove file from scene';
        rmBtn.addEventListener('click', () => callbacks.onRemoveFile(fid));
        top.appendChild(rmBtn);
      }

      row.appendChild(top);

      const bottom = document.createElement('div');
      bottom.className = 'tree-row-bottom';
      const slider = document.createElement('input');
      slider.type = 'range';
      slider.className = 'tree-opacity';
      slider.min = '10';
      slider.max = '100';
      slider.step = '5';
      slider.value = String(Math.round(curOp * 100));
      slider.title = 'Node opacity';
      const opLabel = document.createElement('span');
      opLabel.className = 'tree-op-label';
      opLabel.textContent = `${Math.round(curOp * 100)}%`;
      sliderRefs.set(node.node_id, { slider, label: opLabel });
      slider.addEventListener('input', () => {
        const pct = Math.min(100, Math.max(10, Number(slider.value) || 100));
        const val = pct / 100;
        opLabel.textContent = `${pct}%`;
        for (const id of targets) {
          if (val >= 0.999) {
            opacityMap.delete(id);
          } else {
            opacityMap.set(id, val);
          }
          const ref = sliderRefs.get(id);
          if (ref && ref.slider !== slider) {
            ref.slider.value = String(pct);
            ref.label.textContent = `${pct}%`;
          }
        }
        callbacks.onNodeStateChange(snapshotState());
      });
      bottom.appendChild(slider);
      bottom.appendChild(opLabel);
      row.appendChild(bottom);

      if (node.properties) {
        const details = document.createElement('details');
        const title = document.createElement('summary');
        title.textContent = 'Properties';
        details.appendChild(title);
        for (const text of formatProperties(node.properties, units)) {
          const line = document.createElement('div');
          line.textContent = text;
          details.appendChild(line);
        }
        details.title = 'Approximate surface area from rendered triangles. Center assumes uniform density.';
        row.appendChild(details);
      }
      list.appendChild(row);
    }

    root.appendChild(list);
  };

  return {
    setUnits: (next) => {
      if (next === units) return;
      units = next;
      render();
    },
    setNodes: (next) => {
      nodes = next;
      render();
    },
    setNodeState: (ns) => {
      showConstruction = ns.showConstruction;
      hidden.clear();
      for (const id of ns.hiddenNodes) {
        hidden.add(id);
      }
      opacityMap.clear();
      for (const item of ns.nodeOpacity) {
        opacityMap.set(item.node_id, item.opacity);
      }
      isolated = ns.isolatedNodes ? new Set(ns.isolatedNodes) : null;
      render();
    },
    setOpen: (nextOpen) => {
      open = nextOpen;
      root.classList.toggle('open', open);
      callbacks.onOpenChanged(open);
    },
    isOpen: () => open,
  };
}
