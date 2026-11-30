import React, { useState } from 'react';
import { CheckCircle2, ShieldAlert, Cpu, FolderCog } from 'lucide-react';
import { COPY, type Lang } from '../i18n';
import { executeAction, type CliReport, type WorkspaceBootstrap } from '../api';

interface Props {
  lang: Lang;
  workspace: WorkspaceBootstrap | null;
  doctor: CliReport | null;
  discoveredFactories: string[];
  onRefresh: () => void;
}

export const DoctorEnvPanel: React.FC<Props> = ({
  lang,
  workspace,
  doctor,
  discoveredFactories,
  onRefresh,
}) => {
  const t = COPY[lang];
  const [initModel, setInitModel] = useState(workspace?.project_config?.model || '');
  const [initBatch, setInitBatch] = useState(workspace?.project_config?.batch || '');
  const [initResult, setInitResult] = useState<CliReport | null>(null);
  const [busy, setBusy] = useState(false);

  const handleInit = async () => {
    if (!initModel.trim()) return;
    setBusy(true);
    try {
      const res = await executeAction({
        kind: 'init',
        model: initModel.trim(),
        batch: initBatch.trim() || undefined,
      });
      setInitResult(res);
      onRefresh();
    } finally {
      setBusy(false);
    }
  };

  const capabilities: any[] = doctor?.data?.capabilities || [];

  return (
    <div className="mm-page-pad">
      <div className="mm-grid-2">
        <div className="mm-card">
          <div className="mm-card-header">
            <h2 className="mm-card-title">
              <Cpu size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              {t.doctorStatus}
            </h2>
            <span className="mm-pill mm-mono">{workspace?.platform || 'native'}</span>
          </div>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 6, fontSize: 13 }}>
            <div>
              <span style={{ color: 'var(--mm-secondary)' }}>Project Root: </span>
              <code className="mm-mono">{workspace?.project_root}</code>
            </div>
            <div>
              <span style={{ color: 'var(--mm-secondary)' }}>Python: </span>
              <code className="mm-mono">
                {doctor?.data?.python || workspace?.python_executable || 'unavailable'} (
                {doctor?.data?.python_version || 'unknown'})
              </code>
            </div>
            <div>
              <span style={{ color: 'var(--mm-secondary)' }}>PyTorch: </span>
              {doctor?.data?.torch_available ? (
                <span className="mm-pill mm-pill-ok">
                  <CheckCircle2 size={12} /> {doctor.data.torch_version || 'available'}
                </span>
              ) : (
                <span className="mm-pill mm-pill-warn">
                  <ShieldAlert size={12} /> Not installed in active interpreter
                </span>
              )}
            </div>
          </div>

          <div style={{ marginTop: 12, maxHeight: 320, overflowY: 'auto', display: 'flex', flexDirection: 'column', gap: 5 }}>
            {capabilities.map((cap) => (
              <div
                key={cap.id}
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  gap: 8,
                  padding: '6px 9px',
                  borderRadius: 5,
                  background: 'var(--mm-code-bg)',
                  border: '1px solid var(--mm-rule)',
                }}
              >
                <div>
                  <code style={{ fontSize: 12 }}>{cap.id}</code>
                  {cap.reason && (
                    <div style={{ fontSize: 11.5, color: 'var(--mm-secondary)' }}>{cap.reason}</div>
                  )}
                </div>
                <span
                  className={`mm-pill ${cap.state === 'supported' ? 'mm-pill-ok' : 'mm-pill-warn'}`}
                >
                  {cap.state}
                </span>
              </div>
            ))}
          </div>
        </div>

        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">
              <FolderCog size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              {lang === 'zh' ? '项目默认配置与静态入口发现' : 'Project Initialization & Static Discovery'}
            </h3>
          </div>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>{t.modelFactory}</span>
              <input
                className="mm-input mm-mono"
                value={initModel}
                onChange={(e) => setInitModel(e.target.value)}
                placeholder="examples.models:build_shared"
              />
            </label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>{t.batchFactory}</span>
              <input
                className="mm-input mm-mono"
                value={initBatch}
                onChange={(e) => setInitBatch(e.target.value)}
                placeholder="examples.models:shared_batch"
              />
            </label>
            <button
              type="button"
              className="mm-btn mm-btn-primary"
              disabled={busy || !initModel.trim()}
              onClick={handleInit}
            >
              {t.initProject}
            </button>
            {initResult && (
              <pre className="mm-code-block mm-mono">{JSON.stringify(initResult, null, 2)}</pre>
            )}

            <div style={{ marginTop: 8 }}>
              <div style={{ fontSize: 12, color: 'var(--mm-secondary)', marginBottom: 5 }}>
                Discovered Python Callables ({discoveredFactories.length})
              </div>
              <pre className="mm-code-block mm-mono">
                {discoveredFactories.length
                  ? discoveredFactories.join('\n')
                  : lang === 'zh'
                    ? '当前项目根目录下尚未扫描到 Python 工厂函数'
                    : 'No Python factory callables discovered in project root'}
              </pre>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};
