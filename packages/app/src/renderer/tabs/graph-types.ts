export interface GraphExplorerGPUHandle {
  focusNode: (id: string) => boolean;
}

export interface GraphGPUSettings {
  scope: string;
  granularity: 'file' | 'symbol';
  hideIsolated: boolean;
  symbolKinds: string;
  maxNodes: string;
  colorBy: 'community' | 'language' | 'framework_role';
  showLabels: boolean;
  showFPS: boolean;
  bottlenecks: boolean;
  stressTest: boolean;
}

export const DEFAULT_GRAPH_GPU_SETTINGS: GraphGPUSettings = {
  scope: 'project',
  granularity: 'file',
  hideIsolated: true,
  symbolKinds: '',
  maxNodes: '',
  colorBy: 'community',
  showLabels: true,
  showFPS: false,
  bottlenecks: false,
  stressTest: false,
};

/** Node caps the renderer requests when the Max nodes field is left empty.
    The daemon's own default for symbols is 100,000, which allocates 100k GPU
    points plus per-point textures and JS objects for a cloud nobody can read.
    A graph is a spatial overview; 20k files / 40k symbols keeps it useful. */
export const DEFAULT_GRAPH_MAX_FILES = 20_000;
export const DEFAULT_GRAPH_MAX_SYMBOLS = 40_000;

/** How long a graph may sit off screen before its GPU context and payload are
    released. A quick tab flip keeps the warm canvas; a graph left hidden for
    longer gives its WebGL/GPU buffers and parsed node/edge arrays back and
    rebuilds from the daemon's graph cache on return. */
export const GRAPH_HIDE_TEARDOWN_MS = 30_000;
