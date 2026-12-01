import React, { useState } from 'react';
import {
  CheckCircle2,
  ShieldAlert,
  Cpu,
  FolderCog,
  GitBranch,
  HardDrive,
} from 'lucide-react';
import { COPY, type Lang } from '../i18n';
import { executeAction, type CliReport, type WorkspaceBootstrap } from '../api';
import { soundEngine } from '../engine/soundEngine';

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
  const [srcVariant, setSrcVariant] = useState('working');
  const [dstVariant, setDstVariant] = useState('experiment_branch');
  const [diagOutput, setDiagOutput] = useState<CliReport | null>(null);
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
      setDiagOutput(res);
      soundEngine.playActionStatus(res.status === 'success');
      onRefresh();
    } finally {
      setBusy(false);
    }
  };

  const runEnvProbe = async (kind: 'env_check' | 'env_devices' | 'env_libraries') => {
    setBusy(true);
    try {
      const res = await executeAction({ kind });
      setDiagOutput(res);
      soundEngine.playActionStatus(res.status === 'success');
    } finally {
      setBusy(false);
    }
  };

  const handleCopyVariant = async () => {
    if (!srcVariant.trim() || !dstVariant.trim()) return;
    setBusy(true);
    try {
      const res = await executeAction({
        kind: 'variant_copy',
        source_variant: srcVariant.trim(),
        dest_variant: dstVariant.trim(),
      });
      setDiagOutput(res);
      soundEngine.playActionStatus(res.status === 'success');
      if (res.status === 'success') onRefresh();
    } finally {
      setBusy(false);
    }
  };

  const capabilities: any[] = doctor?.data?.capabilities || [];

  return (
    <div className="mm-page t-panel-enter">
      <div className="mm-grid-2">
        <div className="mm-card">
          <div className="mm-card-header">
            <h2 className="mm-card-title">
              <Cpu size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              [3 / y] {t.doctorStatus}
            </h2>
            <span className="mm-pill mm-mono">{workspace?.platform || 'native'}</span>
          </div>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 6, fontSize: 12.8 }}>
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

          <div style={{ display: 'flex', gap: 6, marginTop: 10, flexWrap: 'wrap' }}>
            <button type="button" className="mm-btn" disabled={busy} onClick={() => runEnvProbe('env_check')}>
              <HardDrive size={13} /> 核对依赖锁 (env check)
            </button>
            <button type="button" className="mm-btn" disabled={busy} onClick={() => runEnvProbe('env_devices')}>
              查询加速设备 (env devices)
            </button>
            <button type="button" className="mm-btn" disabled={busy} onClick={() => runEnvProbe('env_libraries')}>
              环境包清单 (env libraries)
            </button>
          </div>

          <div
            style={{
              marginTop: 12,
              maxHeight: 270,
              overflowY: 'auto',
              display: 'flex',
              flexDirection: 'column',
              gap: 5,
            }}
          >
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
                    <div style={{ fontSize: 11.2, color: 'var(--mm-secondary)' }}>{cap.reason}</div>
                  )}
                </div>
                <span className={`mm-pill ${cap.state === 'supported' ? 'mm-pill-ok' : 'mm-pill-warn'}`}>
                  {cap.state}
                </span>
              </div>
            ))}
          </div>
        </div>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <div className="mm-card">
            <div className="mm-card-header">
              <h3 className="mm-card-title">
                <FolderCog size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
                [c / n] 项目默认入口与静态发现
              </h3>
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              <input
                className="mm-input mm-mono"
                value={initModel}
                onChange={(e) => setInitModel(e.target.value)}
                placeholder="Model factory: examples.models:build_shared"
              />
              <input
                className="mm-input mm-mono"
                value={initBatch}
                onChange={(e) => setInitBatch(e.target.value)}
                placeholder="Batch factory: examples.models:shared_batch"
              />
              <button
                type="button"
                className="mm-btn mm-btn-primary"
                disabled={busy || !initModel.trim()}
                onClick={handleInit}
              >
                {t.initProject}
              </button>
              <div style={{ fontSize: 11.5, color: 'var(--mm-secondary)' }}>
                已静态发现工厂 ({discoveredFactories.length})：
                {discoveredFactories.slice(0, 6).join(', ') || '无'}
              </div>
            </div>
          </div>

          <div className="mm-card">
            <div className="mm-card-header">
              <h3 className="mm-card-title">
                <GitBranch size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
                持久模型变体分支复制 (variant copy)
              </h3>
            </div>
            <div style={{ display: 'flex', gap: 6 }}>
              <input
                className="mm-input mm-mono"
                placeholder="源变体"
                value={srcVariant}
                onChange={(e) => setSrcVariant(e.target.value)}
              />
              <input
                className="mm-input mm-mono"
                placeholder="新分支变体名"
                value={dstVariant}
                onChange={(e) => setDstVariant(e.target.value)}
              />
              <button type="button" className="mm-btn mm-btn-primary" disabled={busy} onClick={handleCopyVariant}>
                复制分支
              </button>
            </div>
          </div>
        </div>
      </div>

      {diagOutput && (
        <div className="mm-card">
          <pre className="mm-code-block mm-mono" style={{ maxHeight: 240 }}>
            {JSON.stringify(diagOutput, null, 2)}
          </pre>
        </div>
      )}
    </div>
  );
};
