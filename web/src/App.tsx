import React, { useCallback, useEffect, useState } from 'react';
import {
  Workflow,
  Stethoscope,
  Activity,
  Cpu,
  Sun,
  Moon,
  Languages,
  RefreshCw,
} from 'lucide-react';
import { COPY, detectLang, type Lang } from './i18n';
import {
  fetchDoctor,
  fetchWorkspace,
  type CliReport,
  type WorkspaceBootstrap,
} from './api';
import { GraphStudio } from './components/GraphStudio';
import { ProbeRepairPanel } from './components/ProbeRepairPanel';
import { TrainingRunsPanel } from './components/TrainingRunsPanel';
import { DoctorEnvPanel } from './components/DoctorEnvPanel';

type TabId = 'graph' | 'probe' | 'train' | 'doctor';

export const App: React.FC = () => {
  const [tab, setTab] = useState<TabId>('graph');
  const [lang, setLang] = useState<Lang>(detectLang);
  const [theme, setTheme] = useState<'dark' | 'light'>(() =>
    localStorage.getItem('mm_theme') === 'light' ? 'light' : 'dark',
  );
  const [workspace, setWorkspace] = useState<WorkspaceBootstrap | null>(null);
  const [doctor, setDoctor] = useState<CliReport | null>(null);
  const [discoveredFactories, setDiscoveredFactories] = useState<string[]>([]);
  const [variant, setVariant] = useState<string>('');
  const [inspectedModules, setInspectedModules] = useState<any[]>([]);
  const [errorBanner, setErrorBanner] = useState<string | null>(null);

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    localStorage.setItem('mm_theme', theme);
  }, [theme]);

  useEffect(() => {
    localStorage.setItem('mm_lang', lang);
  }, [lang]);

  const reloadAll = useCallback(async () => {
    setErrorBanner(null);
    try {
      const ws = await fetchWorkspace();
      setWorkspace(ws);
      const doc = await fetchDoctor();
      setDoctor(doc.doctor);
      const cands: any[] = doc.discovered?.data?.candidates || doc.discovered?.data?.entrypoints || [];
      const names = cands
        .map((c) => (typeof c === 'string' ? c : c?.entrypoint || c?.id))
        .filter((x): x is string => typeof x === 'string');
      setDiscoveredFactories(names);
    } catch (err: any) {
      setErrorBanner(err.message || 'Failed to connect to local Model-Maven server');
    }
  }, []);

  useEffect(() => {
    reloadAll();
  }, [reloadAll]);

  const t = COPY[lang];
  const defaultModel = workspace?.project_config?.model || '';
  const defaultBatch = workspace?.project_config?.batch || '';

  return (
    <div className="mm-app">
      <header className="mm-topbar">
        <div className="mm-brand">
          <span className="mm-logo mm-mono">m-model</span>
          <span style={{ color: 'var(--mm-secondary)' }}>/</span>
          <span className="mm-project-badge mm-mono" title={workspace?.project_root}>
            {workspace?.project_root || 'connecting...'}
          </span>
          {doctor?.data?.torch_available ? (
            <span className="mm-pill mm-pill-ok">PyTorch {doctor.data.torch_version}</span>
          ) : (
            <span className="mm-pill">Web Workbench</span>
          )}
        </div>

        <div className="mm-topbar-actions">
          <select
            className="mm-select mm-mono"
            style={{ width: 175 }}
            value={variant}
            onChange={(e) => setVariant(e.target.value)}
            aria-label="Model Variant"
          >
            <option value="">{t.variantDefault}</option>
            {(workspace?.variants || []).map((v: any) => {
              const name = typeof v === 'string' ? v : v.name;
              return name ? (
                <option key={name} value={name}>
                  variant: {name}
                </option>
              ) : null;
            })}
          </select>

          <button
            type="button"
            className="mm-btn"
            onClick={() => setLang((l) => (l === 'zh' ? 'en' : 'zh'))}
          >
            <Languages size={14} /> {lang === 'zh' ? 'EN' : '中文'}
          </button>

          <button
            type="button"
            className="mm-btn"
            onClick={() => setTheme((th) => (th === 'dark' ? 'light' : 'dark'))}
          >
            {theme === 'dark' ? <Sun size={14} /> : <Moon size={14} />}
          </button>

          <button type="button" className="mm-btn" onClick={reloadAll}>
            <RefreshCw size={14} /> {t.refresh}
          </button>
        </div>
      </header>

      {errorBanner && (
        <div
          style={{
            padding: '6px 16px',
            background: 'var(--mm-error-bg)',
            borderBottom: '1px solid var(--mm-error)',
            color: 'var(--mm-error)',
            fontSize: 12.5,
          }}
        >
          {errorBanner}
        </div>
      )}

      <div className="mm-workspace-body">
        <nav className="mm-sidebar" aria-label="Workbench Sections">
          <div className="mm-nav-list">
            <button
              type="button"
              className={`mm-nav-btn ${tab === 'graph' ? 'active' : ''}`}
              onClick={() => setTab('graph')}
            >
              <Workflow size={15} />
              <span>{t.graphStudio}</span>
            </button>
            <button
              type="button"
              className={`mm-nav-btn ${tab === 'probe' ? 'active' : ''}`}
              onClick={() => setTab('probe')}
            >
              <Stethoscope size={15} />
              <span>{t.probeRepair}</span>
            </button>
            <button
              type="button"
              className={`mm-nav-btn ${tab === 'train' ? 'active' : ''}`}
              onClick={() => setTab('train')}
            >
              <Activity size={15} />
              <span>{t.trainingRuns}</span>
            </button>
            <button
              type="button"
              className={`mm-nav-btn ${tab === 'doctor' ? 'active' : ''}`}
              onClick={() => setTab('doctor')}
            >
              <Cpu size={15} />
              <span>{t.doctorEnv}</span>
            </button>
          </div>

          <div style={{ fontSize: 11, color: 'var(--mm-secondary)', padding: '6px 8px' }}>
            <div>Model-Maven 0.2.0-alpha</div>
            <div className="mm-mono">Protocol v1 · Local Loopback</div>
          </div>
        </nav>

        <main className="mm-main-pane">
          {tab === 'graph' && (
            <GraphStudio
              lang={lang}
              savedGraph={workspace?.model_graph ?? null}
              savedSha256={workspace?.model_graph_sha256 ?? null}
              inspectedModules={inspectedModules}
              onGraphCommitted={reloadAll}
            />
          )}
          {tab === 'probe' && (
            <ProbeRepairPanel
              lang={lang}
              defaultModel={defaultModel}
              defaultBatch={defaultBatch}
              variant={variant}
              discoveredFactories={discoveredFactories}
              onInspectedModules={(mods) => {
                setInspectedModules(mods);
              }}
              onRefreshWorkspace={reloadAll}
            />
          )}
          {tab === 'train' && (
            <TrainingRunsPanel
              lang={lang}
              defaultModel={defaultModel}
              defaultBatch={defaultBatch}
              recentRuns={workspace?.recent_runs ?? []}
              onRefreshRuns={reloadAll}
            />
          )}
          {tab === 'doctor' && (
            <DoctorEnvPanel
              lang={lang}
              workspace={workspace}
              doctor={doctor}
              discoveredFactories={discoveredFactories}
              onRefresh={reloadAll}
            />
          )}
        </main>
      </div>
    </div>
  );
};
