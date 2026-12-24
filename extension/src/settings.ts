import * as vscode from 'vscode';

export interface PartScopeConfig {
  units: 'mm' | 'inch';
  tessellation: 'draft' | 'normal' | 'fine';
  showGrid: boolean;
  upAxis: 'auto' | 'z' | 'y';
  interactiveScale: number;
  maxRemoteFileMB: number;
  sidecarPath: string;
}

export function readConfig(): PartScopeConfig {
  const cfg = vscode.workspace.getConfiguration('partScope');
  return {
    units: cfg.get<'mm' | 'inch'>('units', 'mm'),
    tessellation: cfg.get<'draft' | 'normal' | 'fine'>('tessellation', 'normal'),
    showGrid: cfg.get<boolean>('showGrid', true),
    upAxis: cfg.get<'auto' | 'z' | 'y'>('upAxis', 'auto'),
    interactiveScale: cfg.get<number>('interactiveScale', 0.75),
    maxRemoteFileMB: cfg.get<number>('maxRemoteFileMB', 250),
    sidecarPath: cfg.get<string>('sidecarPath', '').trim(),
  };
}

export function tessellationDeflection(preset: PartScopeConfig['tessellation']): {
  linear: number;
  angular: number;
} {
  switch (preset) {
    case 'draft':
      return { linear: 0.5, angular: 0.55 };
    case 'fine':
      return { linear: 0.03, angular: 0.15 };
    case 'normal':
    default:
      return { linear: 0.1, angular: 0.35 };
  }
}
