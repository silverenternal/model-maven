import React, { useCallback, useEffect, useState } from 'react';
import { Puzzle, Boxes, RefreshCw, Plus, Play } from 'lucide-react';
import { executeAction, executeCliArgv, type CliReport } from '../api';
import { soundEngine } from '../engine/soundEngine';

interface Props {
  defaultModel: string;
  defaultBatch: string;
  variant: string;
}

export const AssemblyComponentsPanel: React.FC<Props> = ({
  defaultModel,
  defaultBatch,
  variant,
}) => {
  const [assemblyReport, setAssemblyReport] = useState<CliReport | null>(null);
  const [componentsReport, setComponentsReport] = useState<CliReport | null>(null);
  const [slotName, setSlotName] = useState('encoder');
  const [slotTarget, setSlotTarget] = useState('');
  const [compId, setCompId] = useState('local/custom_block');
  const [compKind, setCompKind] = useState('layer');
  const [compEntrypoint, setCompEntrypoint] = useState('');
  const [actionOut, setActionOut] = useState<CliReport | null>(null);
  const [busy, setBusy] = useState(false);

  const loadAll = useCallback(async () => {
    setBusy(true);
    try {
      const [asm, comps] = await Promise.all([
        executeAction({
          kind: 'assembly_show',
          model: defaultModel || undefined,
          batch: defaultBatch || undefined,
          variant: variant || undefined,
        }),
        executeAction({ kind: 'component_list' }),
      ]);
      setAssemblyReport(asm);
      setComponentsReport(comps);
    } finally {
      setBusy(false);
    }
  }, [defaultModel, defaultBatch, variant]);

  useEffect(() => {
    loadAll();
  }, [loadAll]);

  const handleBindSlot = async (dryRun: boolean) => {
    if (!slotName.trim() || !slotTarget.trim()) return;
    setBusy(true);
    try {
      const isComp = slotTarget.includes('@') || slotTarget.includes('/');
      const rep = await executeAction({
        kind: 'assembly_set',
        slot: slotName.trim(),
        ...(isComp ? { component: slotTarget.trim() } : { model: slotTarget.trim() }),
        dry_run: dryRun,
      });
      setActionOut(rep);
      soundEngine.playActionStatus(rep.status === 'success');
      if (!dryRun && rep.status === 'success') loadAll();
    } finally {
      setBusy(false);
    }
  };

  const handleDiscoverComponents = async () => {
    setBusy(true);
    try {
      const rep = await executeAction({ kind: 'component_discover' });
      setActionOut(rep);
      soundEngine.playActionStatus(rep.status === 'success');
      loadAll();
    } finally {
      setBusy(false);
    }
  };

  const handleRegisterComponent = async () => {
    if (!compId.trim() || !compEntrypoint.trim()) return;
    setBusy(true);
    try {
      const rep = await executeCliArgv([
        'component',
        'add',
        compId.trim(),
        '--kind',
        compKind,
        '--entrypoint',
        compEntrypoint.trim(),
      ]);
      setActionOut(rep);
      soundEngine.playActionStatus(rep.status === 'success');
      if (rep.status === 'success') loadAll();
    } finally {
      setBusy(false);
    }
  };

  const registeredComponents: any[] = componentsReport?.data?.components || [];
  const seams: any[] = assemblyReport?.data?.seams || assemblyReport?.data?.slots || [];

  return (
    <div className="mm-page t-panel-enter">
      <div className="mm-grid-2">
        {/* Assembly Seams [Key: a] */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">
              <Boxes size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              [a] 根工厂模块装配接缝 (Assembly Seams)
            </h3>
            <button type="button" className="mm-btn" disabled={busy} onClick={loadAll}>
              <RefreshCw size={13} /> 刷新
            </button>
          </div>

          {seams.length > 0 ? (
            <table className="mm-table mm-mono" style={{ marginBottom: 12 }}>
              <thead>
                <tr>
                  <th>Slot</th>
                  <th>Binding</th>
                  <th>Registered Path</th>
                </tr>
              </thead>
              <tbody>
                {seams.map((s: any, idx: number) => (
                  <tr key={idx} onClick={() => setSlotName(s.slot || s.name || '')} style={{ cursor: 'pointer' }}>
                    <td>{s.slot || s.name}</td>
                    <td>{s.binding || s.component || s.factory || 'default'}</td>
                    <td>{Array.isArray(s.registered_paths) ? s.registered_paths.join(', ') : s.path || '-'}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          ) : (
            <pre className="mm-code-block mm-mono" style={{ maxHeight: 160, marginBottom: 12 }}>
              {JSON.stringify(assemblyReport?.data || { status: 'no explicit root factory seams' }, null, 2)}
            </pre>
          )}

          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            <div className="mm-grid-2">
              <input
                className="mm-input mm-mono"
                placeholder="接缝关键字参数 (如 encoder)"
                value={slotName}
                onChange={(e) => setSlotName(e.target.value)}
              />
              <input
                className="mm-input mm-mono"
                placeholder="module:factory 或 namespace/name@0.1.0"
                value={slotTarget}
                onChange={(e) => setSlotTarget(e.target.value)}
              />
            </div>
            <div style={{ display: 'flex', gap: 8 }}>
              <button type="button" className="mm-btn" disabled={busy} onClick={() => handleBindSlot(true)}>
                <Play size={13} /> 预览装配 (--dry-run)
              </button>
              <button
                type="button"
                className="mm-btn mm-btn-primary"
                disabled={busy}
                onClick={() => handleBindSlot(false)}
              >
                提交接缝替换
              </button>
            </div>
          </div>
        </div>

        {/* Component Registry [Key: z] */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">
              <Puzzle size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              [z] 项目扩展组件注册表 (Components)
            </h3>
            <button type="button" className="mm-btn" disabled={busy} onClick={handleDiscoverComponents}>
              扫描环境组件 (Discover)
            </button>
          </div>

          {registeredComponents.length > 0 ? (
            <table className="mm-table mm-mono" style={{ marginBottom: 12 }}>
              <thead>
                <tr>
                  <th>ID@Version</th>
                  <th>Kind</th>
                  <th>Entrypoint</th>
                </tr>
              </thead>
              <tbody>
                {registeredComponents.map((c: any, idx: number) => (
                  <tr
                    key={idx}
                    style={{ cursor: 'pointer' }}
                    onClick={() => setSlotTarget(`${c.id}@${c.version || '0.1.0'}`)}
                  >
                    <td>
                      {c.id}@{c.version || '0.1.0'}
                    </td>
                    <td>{c.kind}</td>
                    <td>{c.entrypoint}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          ) : (
            <div style={{ color: 'var(--mm-secondary)', fontSize: 12.2, marginBottom: 12 }}>
              当前项目尚未注册静态组件。可在下方直接登记现有 Python 工厂。
            </div>
          )}

          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            <div className="mm-grid-2">
              <input
                className="mm-input mm-mono"
                placeholder="namespace/name"
                value={compId}
                onChange={(e) => setCompId(e.target.value)}
              />
              <select
                className="mm-select mm-mono"
                value={compKind}
                onChange={(e) => setCompKind(e.target.value)}
              >
                <option value="layer">layer</option>
                <option value="model">model</option>
                <option value="dataset">dataset</option>
                <option value="transform">transform</option>
                <option value="loss">loss</option>
                <option value="metric">metric</option>
                <option value="trainer">trainer</option>
                <option value="layer-edit-provider">layer-edit-provider</option>
              </select>
            </div>
            <div style={{ display: 'flex', gap: 8 }}>
              <input
                className="mm-input mm-mono"
                placeholder="my_project.layers:build_block"
                value={compEntrypoint}
                onChange={(e) => setCompEntrypoint(e.target.value)}
              />
              <button
                type="button"
                className="mm-btn mm-btn-primary"
                disabled={busy}
                onClick={handleRegisterComponent}
              >
                <Plus size={13} /> 登记
              </button>
            </div>
          </div>
        </div>
      </div>

      {actionOut && (
        <div className="mm-card">
          <div className="mm-card-header">
            <h4 className="mm-card-title">最近组件/装配执行回执 ({actionOut.operation})</h4>
            <span className={`mm-pill ${actionOut.status === 'success' ? 'mm-pill-ok' : 'mm-pill-err'}`}>
              {actionOut.status}
            </span>
          </div>
          <pre className="mm-code-block mm-mono" style={{ maxHeight: 220 }}>
            {JSON.stringify(actionOut, null, 2)}
          </pre>
        </div>
      )}
    </div>
  );
};
