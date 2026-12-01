export interface CliDiagnostic {
  code: string;
  message: string;
  hint?: string;
}

export interface CliReport {
  protocol_version: number;
  operation: string;
  status: string;
  data: Record<string, any>;
  diagnostics?: CliDiagnostic[];
}

export interface WorkspaceBootstrap {
  project_root: string;
  project_name?: string;
  project_state?: 'configured' | 'unconfigured' | 'needs_review' | 'unavailable';
  platform: string;
  python_executable: string | null;
  project_config: Record<string, any> | null;
  config_revision: string | null;
  model_graph: Record<string, any> | null;
  model_graph_sha256: string | null;
  model_recipe?: Record<string, any> | null;
  model_recipe_sha256?: string | null;
  variants: any[];
  recent_runs: any[];
}

function resolveSessionToken(): string {
  const hash = window.location.hash;
  if (hash.startsWith('#token=')) {
    const token = decodeURIComponent(hash.slice('#token='.length).trim());
    if (token) {
      sessionStorage.setItem('mm_session_token', token);
      window.history.replaceState(null, '', window.location.pathname + window.location.search);
      return token;
    }
  }
  const meta = document.querySelector('meta[name="mm-session-token"]')?.getAttribute('content');
  if (meta) {
    sessionStorage.setItem('mm_session_token', meta);
    return meta;
  }
  return sessionStorage.getItem('mm_session_token') ?? '';
}

const SESSION_TOKEN = resolveSessionToken();

export function getSessionToken(): string {
  return SESSION_TOKEN || sessionStorage.getItem('mm_session_token') || '';
}

let lastReportListeners: Array<(report: CliReport) => void> = [];

export function subscribeLastReport(listener: (report: CliReport) => void): () => void {
  lastReportListeners.push(listener);
  return () => {
    lastReportListeners = lastReportListeners.filter((fn) => fn !== listener);
  };
}

function publishReport(report: any) {
  if (report && typeof report === 'object' && typeof report.operation === 'string') {
    for (const fn of lastReportListeners) {
      fn(report as CliReport);
    }
  }
}

async function requestJson<T>(path: string, init?: RequestInit): Promise<T> {
  const headers = new Headers(init?.headers);
  headers.set('X-Model-Maven-Token', getSessionToken());
  if (init?.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }
  const response = await fetch(path, { ...init, headers });
  const payload = await response.json().catch(() => ({
    error: `HTTP ${response.status}`,
  }));
  if (!response.ok && !payload.protocol_version) {
    throw new Error(payload.error || payload.message || `HTTP ${response.status}`);
  }
  publishReport(payload);
  return payload as T;
}

export function fetchWorkspace(): Promise<WorkspaceBootstrap> {
  return requestJson<WorkspaceBootstrap>('/api/v1/workspace');
}

export function fetchDoctor(): Promise<{ doctor: CliReport; discovered: CliReport }> {
  return requestJson('/api/v1/doctor');
}

export function fetchLayerCatalog(): Promise<CliReport> {
  return requestJson<CliReport>('/api/v1/layers/catalog');
}

export function executeAction(body: Record<string, any>): Promise<CliReport> {
  return requestJson<CliReport>('/api/v1/action', {
    method: 'POST',
    body: JSON.stringify(body),
  });
}

export function executeCliArgv(argv: string[], variant?: string): Promise<CliReport> {
  return executeAction({
    kind: 'cli',
    argv,
    ...(variant ? { variant } : {}),
  });
}

export function buildArtifactUrl(relativeOrAbsPath: string): string {
  const token = encodeURIComponent(getSessionToken());
  return `/api/v1/artifact?path=${encodeURIComponent(relativeOrAbsPath)}&token=${token}`;
}

export function planGraphDraft(body: {
  graph: Record<string, any>;
  output_source?: string;
}): Promise<{
  plan: CliReport;
  codegen: CliReport | null;
  draft_sha256: string;
  base_sha256: string;
}> {
  return requestJson('/api/v1/graph/plan', {
    method: 'POST',
    body: JSON.stringify(body),
  });
}

export function commitGraphDraft(body: {
  graph: Record<string, any>;
  if_base: string;
  output_source?: string;
  if_code_plan?: string;
}): Promise<{ save: CliReport; codegen: CliReport | null }> {
  return requestJson('/api/v1/graph/commit', {
    method: 'POST',
    body: JSON.stringify(body),
  });
}

export function openRunStream(
  runId: string,
  onMessage: (event: Record<string, any>) => void,
  onError?: () => void,
): () => void {
  const token = encodeURIComponent(getSessionToken());
  const source = new EventSource(`/api/v1/runs/${encodeURIComponent(runId)}/events?token=${token}`);
  source.onmessage = (evt) => {
    try {
      onMessage(JSON.parse(evt.data));
    } catch {
      // ignore malformed keepalive
    }
  };
  source.onerror = () => {
    if (onError) onError();
  };
  return () => source.close();
}
