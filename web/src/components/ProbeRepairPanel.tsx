import React, { useState } from 'react';
import { Play, Wrench, CheckCircle2, AlertOctagon, Layers } from 'lucide-react';
import { COPY, type Lang } from '../i18n';
import { executeAction, type CliReport } from '../api';

interface Props {
  lang: Lang;
  defaultModel: string;
  defaultBatch: string;
  variant: string;
  discoveredFactories: string[];
  onInspectedModules: (modules: any[]) => void;
  onRefreshWorkspace: () => void;
}

export const ProbeRepairPanel: React.FC<Props> = ({
  lang,
  defaultModel,
  defaultBatch,
  variant,
  discoveredFactories,
  onInspectedModules,
  onRefreshWorkspace,
}) => {
  const t = COPY[lang];
  const [model, setModel] = useState(defaultModel || 'examples.complex_acceptance.contract_repair:build_model');
  const [batch, setBatch] = useState(defaultBatch || 'examples.complex_acceptance.data:changing_batch');
  const [loss, setLoss] = useState('');
  const [report, setReport] = useState<CliReport | null>(null);
  const [repairPath, setRepairPath] = useState('');
  const [repairInFeatures, setRepairInFeatures] = useState('48');
  const [repairTarget, setRepairTarget] = useState<'variant' | 'source'>('variant');
  const [previewReport, setPreviewReport] = useState<CliReport | null>(null);
  const [busy, setBusy] = useState(false);

  const runOp = async (kind: 'inspect' | 'probe' | 'verify') => {
    setBusy(true);
    setPreviewReport(null);
    try {
      const res = await executeAction({
        kind,
        model: model.trim() || undefined,
        batch: batch.trim() || undefined,
        loss: loss.trim() || undefined,
        variant: variant || undefined,
      });
      setReport(res);
      if (kind === 'inspect' && Array.isArray(res.data?.modules)) {
        onInspectedModules(res.data.modules);
      }
      const lastCall = res.data?.failure_location?.last_observed_module_call;
      const alias = lastCall?.alias_paths?.[0];
      if (alias) setRepairPath(alias);
    } finally {
      setBusy(false);
    }
  };

  const handlePreviewRepair = async () => {
    if (!repairPath.trim()) return;
    setBusy(true);
    try {
      const res = await executeAction({
        kind: 'layer_set',
        path: repairPath.trim(),
        params: { in_features: Number.parseInt(repairInFeatures, 10) || 48 },
        model: model.trim() || undefined,
        batch: batch.trim() || undefined,
        variant: variant || undefined,
        target: repairTarget,
        dry_run: true,
      });
      setPreviewReport(res);
    } finally {
      setBusy(false);
    }
  };

  const handleCommitRepair = async () => {
    if (!repairPath.trim()) return;
    setBusy(true);
    try {
      const commitRes = await executeAction({
        kind: 'layer_set',
        path: repairPath.trim(),
        params: { in_features: Number.parseInt(repairInFeatures, 10) || 48 },
        model: model.trim() || undefined,
        batch: batch.trim() || undefined,
        variant: variant || (repairTarget === 'variant' ? 'working' : undefined),
        target: repairTarget,
        dry_run: false,
      });
      setPreviewReport(commitRes);
      onRefreshWorkspace();
    } finally {
      setBusy(false);
    }
  };

  const lastCall = report?.data?.failure_location?.last_observed_module_call;
  const calls: any[] = report?.data?.calls || [];
  const modules: any[] = report?.data?.modules || [];

  // Extract observed vs declared last-axis dimensions when mismatch occurs
  const observedShape: number[] | null =
    lastCall?.inputs?.shape ||
    lastCall?.inputs?.items?.args?.items?.[0]?.shape ||
    null;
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
    <div className="mm-page-pad">
      <div className="mm-card">
        <div className="mm-card-header">
          <h2 className="mm-card-title">{t.probeRepair}</h2>
          <span className="mm-pill mm-mono">
            {variant ? `variant: ${variant}` : t.variantDefault}
          </span>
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
            style={{ maxWidth: 320 }}
            value={loss}
            onChange={(e) => setLoss(e.target.value)}
            placeholder={t.lossFactory}
          />
          <button type="button" className="mm-btn" disabled={busy} onClick={() => runOp('inspect')}>
            <Layers size={14} /> {t.runInspect}
          </button>
          <button
            type="button"
            className="mm-btn mm-btn-primary"
            disabled={busy}
            onClick={() => runOp('probe')}
          >
            <Play size={14} /> {t.runProbe}
          </button>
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

      {report && (
        <div className="mm-grid-2">
          <div className="mm-card">
            <div className="mm-card-header">
              <h3 className="mm-card-title">
                {lang === 'zh' ? '执行结果与调用追踪' : 'Execution Report & Invocation Trace'}
              </h3>
              <span className={`mm-pill ${report.status === 'success' ? 'mm-pill-ok' : 'mm-pill-err'}`}>
                {report.status === 'success' ? <CheckCircle2 size={12} /> : <AlertOctagon size={12} />}
                {report.operation} · {report.status}
              </span>
            </div>

            {report.diagnostics?.map((d, idx) => (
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
                  <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>{t.actualInput}</span>
                  <div className="mm-axis-track">
                    <div
                      className="mm-axis-fill mismatch"
                      style={{ width: `${(actualDim / maxAxis) * 100}%` }}
                    />
                  </div>
                  <code style={{ fontWeight: 700 }}>{actualDim}</code>
                </div>
                {expectedDim !== null && (
                  <div className="mm-axis-bar-row">
                    <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>{t.expectedDim}</span>
                    <div className="mm-axis-track">
                      <div
                        className="mm-axis-fill"
                        style={{ width: `${(expectedDim / maxAxis) * 100}%` }}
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
                  Observed Module Calls ({calls.length})
                </div>
                <div style={{ maxHeight: 230, overflowY: 'auto', display: 'flex', flexDirection: 'column', gap: 4 }}>
                  {calls.map((c, idx) => (
                    <div
                      key={idx}
                      style={{
                        padding: '5px 8px',
                        borderRadius: 4,
                        background: 'var(--mm-code-bg)',
                        border: '1px solid var(--mm-rule)',
                        fontSize: 12,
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
              <div>
                <div style={{ fontSize: 12, color: 'var(--mm-secondary)', marginBottom: 6 }}>
                  Inspected Modules ({modules.length})
                </div>
                <pre className="mm-code-block mm-mono">
                  {modules
                    .slice(0, 40)
                    .map((m) => `${m.path} · ${m.type} ${m.shape ? JSON.stringify(m.shape) : ''}`)
                    .join('\n')}
                </pre>
              </div>
            )}
          </div>

          <div className="mm-card">
            <div className="mm-card-header">
              <h3 className="mm-card-title">
                <Wrench size={14} style={{ verticalAlign: 'middle', marginRight: 6 }} />
                {lang === 'zh' ? '持久变体 / 源码参数修复台' : 'Persistent Variant / Source Layer Repair'}
              </h3>
            </div>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>Target Layer Path</span>
                <input
                  className="mm-input mm-mono"
                  value={repairPath}
                  onChange={(e) => setRepairPath(e.target.value)}
                  placeholder="model.fusion.video_projection"
                />
              </label>
              <div className="mm-grid-2">
                <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                  <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>Candidate in_features</span>
                  <input
                    className="mm-input mm-mono"
                    value={repairInFeatures}
                    onChange={(e) => setRepairInFeatures(e.target.value)}
                  />
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                  <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>Edit Target</span>
                  <select
                    className="mm-select"
                    value={repairTarget}
                    onChange={(e) => setRepairTarget(e.target.value as 'variant' | 'source')}
                  >
                    <option value="variant">Variant (working.json)</option>
                    <option value="source">Python Source (--target source)</option>
                  </select>
                </label>
              </div>
              <div style={{ display: 'flex', gap: 8, marginTop: 4 }}>
                <button
                  type="button"
                  className="mm-btn"
                  disabled={busy || !repairPath.trim()}
                  onClick={handlePreviewRepair}
                >
                  {t.previewRepair}
                </button>
                {previewReport?.status === 'success' && previewReport.data?.committed === false && (
                  <button
                    type="button"
                    className="mm-btn mm-btn-primary"
                    disabled={busy}
                    onClick={handleCommitRepair}
                  >
                    {t.commitRepair}
                  </button>
                )}
              </div>
              {previewReport && (
                <pre className="mm-code-block mm-mono" style={{ marginTop: 6 }}>
                  {JSON.stringify(previewReport, null, 2)}
                </pre>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
