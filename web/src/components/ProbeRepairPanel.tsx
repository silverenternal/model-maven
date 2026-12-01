import React, { useEffect, useState } from 'react';
import {
  Play,
  Wrench,
  CheckCircle2,
  AlertOctagon,
  Layers,
  Undo2,
  Redo2,
  Crosshair,
} from 'lucide-react';
import { COPY, type Lang } from '../i18n';
import { executeAction, type CliReport } from '../api';
import { soundEngine } from '../engine/soundEngine';

interface Props {
  lang: Lang;
  defaultModel: string;
  defaultBatch: string;
  variant: string;
  initialTargetMode?: 'variant' | 'source';
  initialFocusPath?: string;
  discoveredFactories: string[];
  onInspectedModules: (modules: any[]) => void;
  onRefreshWorkspace: () => void;
}

export const ProbeRepairPanel: React.FC<Props> = ({
  lang,
  defaultModel,
  defaultBatch,
  variant,
  initialTargetMode = 'variant',
  initialFocusPath = '',
  discoveredFactories,
  onInspectedModules,
  onRefreshWorkspace,
}) => {
  const t = COPY[lang];
  const [model, setModel] = useState(
    defaultModel || 'examples.complex_acceptance.contract_repair:build_model',
  );
  const [batch, setBatch] = useState(
    defaultBatch || 'examples.complex_acceptance.data:changing_batch',
  );
  const [loss, setLoss] = useState('');
  const [report, setReport] = useState<CliReport | null>(null);

  const [editOp, setEditOp] = useState<'set' | 'replace' | 'add' | 'remove'>('set');
  const [repairPath, setRepairPath] = useState(initialFocusPath);
  const [paramKey, setParamKey] = useState('in_features');
  const [paramValue, setParamValue] = useState('48');
  const [replaceType, setReplaceType] = useState('Linear');
  const [repairTarget, setRepairTarget] = useState<'variant' | 'source'>(initialTargetMode);
  const [previewReport, setPreviewReport] = useState<CliReport | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setRepairTarget(initialTargetMode);
  }, [initialTargetMode]);

  useEffect(() => {
    if (initialFocusPath) setRepairPath(initialFocusPath);
  }, [initialFocusPath]);

  const runOp = async (kind: 'inspect' | 'probe' | 'verify', localOnly = false) => {
    setBusy(true);
    setPreviewReport(null);
    try {
      const res = await executeAction({
        kind,
        model: model.trim() || undefined,
        batch: batch.trim() || undefined,
        loss: loss.trim() || undefined,
        path: localOnly && repairPath.trim() ? repairPath.trim() : undefined,
        local: localOnly || undefined,
        variant: variant || undefined,
      });
      setReport(res);
      soundEngine.playActionStatus(res.status === 'success');
      if (Array.isArray(res.data?.modules)) {
        onInspectedModules(res.data.modules);
      }
      const lastCall = res.data?.failure_location?.last_observed_module_call;
      const alias = lastCall?.alias_paths?.[0];
      if (alias) setRepairPath(alias);
    } finally {
      setBusy(false);
    }
  };

  const executeLayerEdit = async (dryRun: boolean) => {
    if (!repairPath.trim()) return;
    setBusy(true);
    try {
      let parsedVal: any = paramValue;
      const asNum = Number(paramValue);
      if (paramValue.trim() !== '' && !Number.isNaN(asNum)) parsedVal = asNum;

      const common = {
        model: model.trim() || undefined,
        batch: batch.trim() || undefined,
        variant: variant || (!dryRun && repairTarget === 'variant' ? 'working' : undefined),
        target: repairTarget,
        dry_run: dryRun,
      };

      let res: CliReport;
      if (editOp === 'set') {
        res = await executeAction({
          ...common,
          kind: 'layer_set',
          path: repairPath.trim(),
          params: { [paramKey.trim() || 'in_features']: parsedVal },
        });
      } else if (editOp === 'replace') {
        res = await executeAction({
          ...common,
          kind: 'layer_replace',
          path: repairPath.trim(),
          layer_type: replaceType,
          params: paramKey.trim() ? { [paramKey.trim()]: parsedVal } : undefined,
        });
      } else if (editOp === 'add') {
        res = await executeAction({
          ...common,
          kind: 'layer_add',
          parent: repairPath.trim(),
          layer_type: replaceType,
          params: paramKey.trim() ? { [paramKey.trim()]: parsedVal } : undefined,
        });
      } else {
        res = await executeAction({
          ...common,
          kind: 'layer_remove',
          path: repairPath.trim(),
          strategy: 'bypass',
        });
      }

      setPreviewReport(res);
      soundEngine.playActionStatus(res.status === 'success');
      if (!dryRun && res.status === 'success') {
        onRefreshWorkspace();
      }
    } finally {
      setBusy(false);
    }
  };

  const runUndoRedo = async (kind: 'layer_undo' | 'layer_redo') => {
    setBusy(true);
    try {
      const res = await executeAction({
        kind,
        target: repairTarget,
        variant: variant || (repairTarget === 'variant' ? 'working' : undefined),
        dry_run: false,
      });
      setPreviewReport(res);
      soundEngine.playActionStatus(res.status === 'success');
      onRefreshWorkspace();
    } finally {
      setBusy(false);
    }
  };

  const lastCall = report?.data?.failure_location?.last_observed_module_call;
  const calls: any[] = report?.data?.calls || [];
  const modules: any[] = report?.data?.modules || [];

  const observedShape: number[] | null =
    lastCall?.inputs?.shape || lastCall?.inputs?.items?.args?.items?.[0]?.shape || null;
  const actualDim = observedShape ? observedShape[observedShape.length - 1] : null;
  const diagText = report?.diagnostics?.[0]?.message || '';
  const matchExpected = diagText.match(/(\d+)\s*[^\d]+\s*(\d+)/);
  const expectedDim =
    matchExpected && actualDim
      ? Number(matchExpected[1]) === actualDim
        ? Number(matchExpected[2])
        : Number(matchExpected[1])
      : null;
  const maxAxis = Math.max(actualDim || 1, expectedDim || 1, 1);

  return (
    <div className="mm-page t-panel-enter">
      <div className="mm-card">
        <div className="mm-card-header">
          <h2 className="mm-card-title">{t.probeRepair}</h2>
          <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
            <span className="mm-pill mm-mono">
              {variant ? `variant: ${variant}` : t.variantDefault}
            </span>
          </div>
        </div>

        <div className="mm-grid-2">
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>{t.modelFactory}</span>
            <input
              list="mm-discovered-list"
              className="mm-input mm-mono"
              value={model}
              onChange={(e) => setModel(e.target.value)}
              placeholder="my_project.model:build_model"
            />
          </label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>{t.batchFactory}</span>
            <input
              list="mm-discovered-list"
              className="mm-input mm-mono"
              value={batch}
              onChange={(e) => setBatch(e.target.value)}
              placeholder="my_project.data:example_batch"
            />
          </label>
        </div>
        <datalist id="mm-discovered-list">
          {discoveredFactories.map((item) => (
            <option key={item} value={item} />
          ))}
        </datalist>

        <div style={{ marginTop: 10, display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
          <input
            className="mm-input mm-mono"
            style={{ maxWidth: 280 }}
            value={loss}
            onChange={(e) => setLoss(e.target.value)}
            placeholder={t.lossFactory}
          />
          <button type="button" className="mm-btn" disabled={busy} onClick={() => runOp('inspect')}>
            <Layers size={14} /> [1] {t.runInspect}
          </button>
          <button
            type="button"
            className="mm-btn mm-btn-primary"
            disabled={busy}
            onClick={() => runOp('probe')}
          >
            <Play size={14} /> [2] {t.runProbe}
          </button>
          {repairPath.trim() && (
            <button
              type="button"
              className="mm-btn"
              disabled={busy}
              onClick={() => runOp('probe', true)}
            >
              <Crosshair size={14} /> [8] 局部隔离重放 (--local)
            </button>
          )}
          <button
            type="button"
            className="mm-btn"
            disabled={busy || !loss.trim()}
            onClick={() => runOp('verify')}
          >
            <CheckCircle2 size={14} /> {t.runVerify}
          </button>
        </div>
      </div>

      <div className="mm-grid-2">
        {/* Call Failure Stop-Point Provenance (failure.rs) */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">断点溯源与逐调用证据链 (failure.rs)</h3>
            {report && (
              <span className={`mm-pill ${report.status === 'success' ? 'mm-pill-ok' : 'mm-pill-err'}`}>
                {report.status === 'success' ? <CheckCircle2 size={12} /> : <AlertOctagon size={12} />}
                {report.operation} · {report.status}
              </span>
            )}
          </div>

          {!report && (
            <div style={{ color: 'var(--mm-secondary)', fontSize: 12.2 }}>
              点击上方 <code>[1] Inspect</code> 或 <code>[2] Probe</code> 获取模块树或真实前向断点追踪。
            </div>
          )}

          {report?.diagnostics?.map((d, idx) => (
            <div
              key={idx}
              style={{
                padding: 10,
                borderRadius: 6,
                background: 'var(--mm-error-bg)',
                border: '1px solid var(--mm-error)',
                marginBottom: 10,
              }}
            >
              <div className="mm-mono" style={{ fontWeight: 700, color: 'var(--mm-error)' }}>
                × {d.code}
              </div>
              <div style={{ marginTop: 3 }}>{d.message}</div>
              {d.hint && (
                <div style={{ marginTop: 4, fontSize: 12, color: 'var(--mm-secondary)' }}>
                  {d.hint}
                </div>
              )}
            </div>
          ))}

          {actualDim !== null && (
            <div style={{ marginBottom: 12 }}>
              <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 6 }}>
                {t.axisComparison}
              </div>
              <div className="mm-axis-bar-row">
                <span style={{ fontSize: 12, color: 'var(--mm-secondary)', minWidth: 92 }}>
                  {t.actualInput}
                </span>
                <div className="mm-axis-bar-track">
                  <div
                    className="mm-axis-bar-fill"
                    style={{
                      width: `${(actualDim / maxAxis) * 100}%`,
                      background: 'var(--mm-error)',
                    }}
                  />
                </div>
                <code style={{ fontWeight: 700 }}>{actualDim}</code>
              </div>
              {expectedDim !== null && (
                <div className="mm-axis-bar-row">
                  <span style={{ fontSize: 12, color: 'var(--mm-secondary)', minWidth: 92 }}>
                    {t.expectedDim}
                  </span>
                  <div className="mm-axis-bar-track">
                    <div
                      className="mm-axis-bar-fill"
                      style={{
                        width: `${(expectedDim / maxAxis) * 100}%`,
                        background: 'var(--mm-accent)',
                      }}
                    />
                  </div>
                  <code>{expectedDim}</code>
                </div>
              )}
            </div>
          )}

          {calls.length > 0 && (
            <div>
              <div style={{ fontSize: 12, color: 'var(--mm-secondary)', marginBottom: 6 }}>
                Observed Module Calls ({calls.length}) — 点击任意调用自动填入修复路径
              </div>
              <div style={{ maxHeight: 240, overflowY: 'auto', display: 'flex', flexDirection: 'column', gap: 4 }}>
                {calls.map((c, idx) => (
                  <div
                    key={idx}
                    style={{
                      padding: '5px 8px',
                      borderRadius: 4,
                      background: 'var(--mm-code-bg)',
                      border: '1px solid var(--mm-rule)',
                      fontSize: 12,
                      cursor: 'pointer',
                    }}
                    onClick={() => c.alias_paths?.[0] && setRepairPath(c.alias_paths[0])}
                  >
                    <code style={{ color: 'var(--mm-accent)' }}>
                      #{idx + 1} {c.alias_paths?.[0] || '(unregistered)'}
                    </code>{' '}
                    <span style={{ color: 'var(--mm-secondary)' }}>· {c.module_type}</span>
                  </div>
                ))}
              </div>
            </div>
          )}

          {modules.length > 0 && calls.length === 0 && (
            <pre className="mm-code-block mm-mono" style={{ maxHeight: 250 }}>
              {modules
                .slice(0, 45)
                .map((m) => `${m.path} · ${m.type} ${m.shape ? JSON.stringify(m.shape) : ''}`)
                .join('\n')}
            </pre>
          )}
        </div>

        {/* Dual-Target Variant / Source Transaction Editor + Live Diff (diff.rs) */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">
              <Wrench size={14} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              [w / h] 变体与源码双目标事务编辑器 (Live Diff)
            </h3>
            <div style={{ display: 'flex', gap: 4 }}>
              <button
                type="button"
                className="mm-btn"
                title="Undo last layer edit"
                disabled={busy}
                onClick={() => runUndoRedo('layer_undo')}
              >
                <Undo2 size={13} /> Undo
              </button>
              <button
                type="button"
                className="mm-btn"
                title="Redo layer edit"
                disabled={busy}
                onClick={() => runUndoRedo('layer_redo')}
              >
                <Redo2 size={13} /> Redo
              </button>
            </div>
          </div>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
              <div className="mm-segmented">
                <button
                  type="button"
                  className={`mm-seg-btn ${repairTarget === 'variant' ? 'active' : ''}`}
                  onClick={() => setRepairTarget('variant')}
                >
                  [w] Variant 变体
                </button>
                <button
                  type="button"
                  className={`mm-seg-btn ${repairTarget === 'source' ? 'active' : ''}`}
                  onClick={() => setRepairTarget('source')}
                >
                  [h] Source 源码
                </button>
              </div>

              <div className="mm-segmented">
                {(['set', 'replace', 'add', 'remove'] as const).map((op) => (
                  <button
                    key={op}
                    type="button"
                    className={`mm-seg-btn ${editOp === op ? 'active' : ''}`}
                    onClick={() => setEditOp(op)}
                  >
                    {op}
                  </button>
                ))}
              </div>
            </div>

            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>
                {editOp === 'add' ? 'Parent Container Path' : 'Target Layer Path'}
              </span>
              <input
                className="mm-input mm-mono"
                value={repairPath}
                onChange={(e) => setRepairPath(e.target.value)}
                placeholder="model.fusion.video_projection"
              />
            </label>

            {(editOp === 'replace' || editOp === 'add') && (
              <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>Layer Type (--type)</span>
                <select
                  className="mm-select mm-mono"
                  value={replaceType}
                  onChange={(e) => setReplaceType(e.target.value)}
                >
                  <option value="Linear">Linear</option>
                  <option value="Identity">Identity</option>
                  <option value="ReLU">ReLU</option>
                  <option value="GELU">GELU</option>
                  <option value="LayerNorm">LayerNorm</option>
                  <option value="Dropout">Dropout</option>
                </select>
              </label>
            )}

            {editOp !== 'remove' && (
              <div className="mm-grid-2">
                <input
                  className="mm-input mm-mono"
                  placeholder="参数名 (如 in_features)"
                  value={paramKey}
                  onChange={(e) => setParamKey(e.target.value)}
                />
                <input
                  className="mm-input mm-mono"
                  placeholder="参数值 (如 48)"
                  value={paramValue}
                  onChange={(e) => setParamValue(e.target.value)}
                />
              </div>
            )}

            <div style={{ display: 'flex', gap: 8, marginTop: 4 }}>
              <button
                type="button"
                className="mm-btn"
                disabled={busy || !repairPath.trim()}
                onClick={() => executeLayerEdit(true)}
              >
                {t.previewRepair}
              </button>
              {previewReport?.status === 'success' && previewReport.data?.committed === false && (
                <button
                  type="button"
                  className="mm-btn mm-btn-primary"
                  disabled={busy}
                  onClick={() => executeLayerEdit(false)}
                >
                  {t.commitRepair}
                </button>
              )}
            </div>

            {previewReport && (
              <div>
                <div style={{ fontSize: 11.5, color: 'var(--mm-accent)', marginBottom: 4 }}>
                  {previewReport.data?.committed
                    ? '✓ CLI 报告已原子提交'
                    : '预览 · 尚未提交 (Before / After Diff Evidence)'}
                </div>
                <pre className="mm-code-block mm-mono" style={{ maxHeight: 220 }}>
                  {JSON.stringify(previewReport.data || previewReport, null, 2)}
                </pre>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
};
