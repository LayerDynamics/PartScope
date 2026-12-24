import type { SceneNodeMeta } from './protocol';

export function remapNodes(before: SceneNodeMeta[], after: SceneNodeMeta[], files: Map<number, number>) {
  const key = (node: SceneNodeMeta, file: number) =>
    JSON.stringify([file, node.parent_id === null, node.is_construction, node.name]);
  const matches = new Map<string, number[]>();
  for (const node of [...after].reverse()) {
    const k = key(node, node.file_id ?? 1);
    const occurrences = matches.get(k) ?? [];
    occurrences.push(node.node_id);
    matches.set(k, occurrences);
  }
  const result = new Map<number, number>();
  for (const node of before) {
    const file = files.get(node.file_id ?? 1);
    if (file === undefined) continue;
    const id = matches.get(key(node, file))?.pop();
    if (id !== undefined) result.set(node.node_id, id);
  }
  return result;
}
