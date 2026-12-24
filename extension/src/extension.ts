import * as vscode from 'vscode';
import { CadEditorProvider } from './CadEditorProvider';
import { SidecarClient } from './sidecar';

export function activate(context: vscode.ExtensionContext): void {
  const output = vscode.window.createOutputChannel('PartScope');
  const statusBar = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Right, 100);
  const sidecar = new SidecarClient(context, output);
  const provider = new CadEditorProvider(context, sidecar, statusBar);
  const opts: vscode.WebviewPanelOptions = { retainContextWhenHidden: false };

  context.subscriptions.push(
    output,
    statusBar,
    sidecar,
    provider,
    vscode.window.registerCustomEditorProvider('partScope.cadEditor', provider, {
      webviewOptions: opts,
      supportsMultipleEditorsPerDocument: false,
    }),
    vscode.window.registerCustomEditorProvider('partScope.meshTextEditor', provider, {
      webviewOptions: opts,
      supportsMultipleEditorsPerDocument: false,
    }),
    vscode.commands.registerCommand('partScope.openModel', async (uri?: vscode.Uri) => {
      if (uri instanceof vscode.Uri) {
        await vscode.commands.executeCommand('vscode.open', uri);
        return;
      }
      const picked = await vscode.window.showOpenDialog({
        canSelectMany: false,
        filters: {
          '3D / CAD Models': [
            'step', 'stp', 'iges', 'igs', 'brep', 'brp',
            'stl', 'obj', 'ply', '3mf', 'glb', 'gltf',
          ],
        },
      });
      if (picked?.[0]) {
        await vscode.commands.executeCommand('vscode.open', picked[0]);
      }
    }),
    vscode.commands.registerCommand('partScope.addFile', async () => {
      await provider.addFileToActive();
    }),
    vscode.commands.registerCommand('partScope.removeFile', async () => {
      await provider.removeFileFromActive();
    }),
    vscode.commands.registerCommand('partScope.saveSnapshot', async () => {
      await provider.saveSnapshotFromActive();
    }),
  );
}

export function deactivate(): void {
  // All resources are owned and disposed via context.subscriptions.
}
