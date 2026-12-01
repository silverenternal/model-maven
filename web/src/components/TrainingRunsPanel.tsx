import React, { useEffect, useMemo, useState } from 'react';
import {
  Activity,
  Play,
  Square,
  Zap,
  RefreshCw,
  GitCompare,
  Bookmark,
  PackageOpen,
  Award,
} from 'lucide-react';
import { COPY, type Lang } from '../i18n';
import { executeAction, openRunStream, type CliReport } from '../api';
import { soundEngine } from '../engine/soundEngine';

interface Props {
  lang: Lang;
  defaultModel: string;
  defaultBatch: string;
  recentRuns: any[];
  onRefreshRuns: () => void;
}

export const TrainingRunsPanel: React.FC<Props> = ({
  lang,
  defaultModel,
  defaultBatch,
  recentRuns,
  onRefreshRuns,
}) => {
  const t = COPY[lang];
  const [mode, setMode] = useState<
    'managed-step' | 'manual-step' | 'external-loop' | 'generic-loop'
  >('managed-step');
  const [model, setModel] = useState(defaultModel || 'examples.models:build_classifier');
  const [batch, setBatch] = useState(defaultBatch || 'examples.models:classification_batch');
  const [stepOrLoop, setStepOrLoop] = useState('examples.models:classification_training_step');
  const [steps, setSteps] = useState('20');
  const [lr, setLr] = useState('0.001');
  const [detach, setDetach] = useState(true);
  const [activeRunId, setActiveRunId] = useState<string | null>(recentRuns[0]?.id || null);
  const [compareRightId, setCompareRightId] = useState<string>('');
  const [compareReport, setCompareReport] = useState<CliReport | null>(null);
  const [selectedRunDetail, setSelectedRunDetail] = useState<CliReport | null>(null);
  const [liveProgress, setLiveProgress] = useState<Array<{ step: number; loss: number }>>([]);
  const [lastLaunch, setLastLaunch] = useState<CliReport | null>(null);

  // Evaluate & Export controls
  const [evaluator, setEvaluator] = useState('');
  const [evalData, setEvalData] = useState('');
  const [exportDir, setExportDir] = useState('./exported_run_bundle');
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!activeRunId) return;
    let cancelled = false;
    setLiveProgress([]);
    executeAction({ kind: 'runs_show', run_id: activeRunId }).then((res) => {
      if (!cancelled) setSelectedRunDetail(res);
    });
    const unsubscribe = openRunStream(activeRunId, (evt) => {
      if (evt.type === 'progress' && typeof evt.step === 'number') {
        const lossVal =
          typeof evt.mean_loss === 'number'
            ? evt.mean_loss
            : typeof evt.metrics?.loss === 'number'
              ? evt.metrics.loss
              : null;
        if (lossVal !== null) {
          setLiveProgress((prev) => {
            if (prev.some((p) => p.step === evt.step)) return prev;
            return [...prev, { step: evt.step, loss: lossVal }];
          });
        }
      } else if (evt.type === 'status') {
        soundEngine.playActionStatus(evt.status === 'completed');
        executeAction({ kind: 'runs_show', run_id: activeRunId }).then((res) => {
          if (!cancelled) setSelectedRunDetail(res);
        });
        onRefreshRuns();
      }
    });
    return () => {
      cancelled = true;
      unsubscribe();
    };
  }, [activeRunId, onRefreshRuns]);

  const launch = async (isTrial: boolean) => {
    setBusy(true);
    try {
      const reqId = `webui-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      const res = await executeAction({
        kind:
          mode === 'generic-loop'
            ? isTrial
              ? 'loop_trial'
              : 'loop_run'
            : isTrial
              ? 'try_run'
              : 'train_run',
        training_mode: mode === 'generic-loop' ? undefined : mode,
        model: mode === 'generic-loop' ? undefined : model.trim() || undefined,
        batch:
          mode === 'generic-loop' || mode === 'external-loop'
            ? undefined
            : batch.trim() || undefined,
        step: mode === 'managed-step' || mode === 'manual-step' ? stepOrLoop.trim() : undefined,
        loop_entry:
          mode === 'external-loop' || mode === 'generic-loop' ? stepOrLoop.trim() : undefined,
        steps: Number.parseInt(steps, 10) || 10,
        lr: Number.parseFloat(lr) || undefined,
        detach: !isTrial && detach,
        request_id: !isTrial ? reqId : undefined,
      });
      setLastLaunch(res);
      soundEngine.playActionStatus(res.status === 'success');
      const runId = res.data?.run_id;
      if (typeof runId === 'string') setActiveRunId(runId);
      onRefreshRuns();
    } finally {
      setBusy(false);
    }
  };

  const stopRun = async (force: boolean) => {
    if (!activeRunId) return;
    setBusy(true);
    try {
      const res = await executeAction({ kind: 'runs_stop', run_id: activeRunId, force });
      setLastLaunch(res);
      onRefreshRuns();
    } finally {
      setBusy(false);
    }
  };

  const handleCompareRuns = async () => {
    if (!activeRunId || !compareRightId) return;
    setBusy(true);
    try {
      const res = await executeAction({
        kind: 'runs_compare',
        run_id: activeRunId,
        right_run_id: compareRightId,
      });
      setCompareReport(res);
      soundEngine.playActionStatus(res.status === 'success');
    } finally {
      setBusy(false);
    }
  };

  const handleKeepRun = async () => {
    if (!activeRunId) return;
    await executeAction({ kind: 'runs_keep', run_id: activeRunId });
    onRefreshRuns();
  };

  const handleEvaluate = async () => {
    if (!activeRunId || !evaluator.trim() || !evalData.trim()) return;
    setBusy(true);
    try {
      const res = await executeAction({
        kind: 'evaluate',
        run_id: activeRunId,
        evaluator: evaluator.trim(),
        dataset: evalData.trim(),
      });
      setCompareReport(res);
      soundEngine.playActionStatus(res.status === 'success');
    } finally {
      setBusy(false);
    }
  };

  const handleExportBundle = async () => {
    if (!exportDir.trim()) return;
    setBusy(true);
    try {
      const res = await executeAction({
        kind: 'export_bundle',
        run_id: activeRunId || undefined,
        export_dir: exportDir.trim(),
      });
      setCompareReport(res);
      soundEngine.playActionStatus(res.status === 'success');
    } finally {
      setBusy(false);
    }
  };

  const chartPoints = useMemo(() => {
    if (liveProgress.length < 2) return '';
    const minLoss = Math.min(...liveProgress.map((p) => p.loss));
    const maxLoss = Math.max(...liveProgress.map((p) => p.loss));
    const span = Math.max(maxLoss - minLoss, 1e-6);
    return liveProgress
      .map((p, i) => {
        const x = (i / (liveProgress.length - 1)) * 360 + 10;
        const y = 110 - ((p.loss - minLoss) / span) * 95;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(' ');
  }, [liveProgress]);

  const activeStatus = selectedRunDetail?.data?.record?.status;

  return (
    <div className="mm-page t-panel-enter">
      <div className="mm-grid-2">
        <div className="mm-card">
          <div className="mm-card-header">
            <h2 className="mm-card-title">[r] {t.trainingRuns}</h2>
            <span className="mm-pill">Supervised Checkpoint Engine</span>
          </div>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            <div className="mm-grid-2">
              <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>Training Mode</span>
                <select
                  className="mm-select"
                  value={mode}
                  onChange={(e) => setMode(e.target.value as any)}
                >
                  <option value="managed-step">managed-step (AdamW)</option>
                  <option value="manual-step">manual-step (Multi-Optimizer)</option>
                  <option value="external-loop">external-loop (PyTorch Loop)</option>
                  <option value="generic-loop">loop-run (Framework-Free Python)</option>
                </select>
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>Steps & Learning Rate</span>
                <div style={{ display: 'flex', gap: 6 }}>
                  <input
                    className="mm-input mm-mono"
                    value={steps}
                    onChange={(e) => setSteps(e.target.value)}
                    placeholder="steps"
                  />
                  <input
                    className="mm-input mm-mono"
                    value={lr}
                    onChange={(e) => setLr(e.target.value)}
                    placeholder="lr"
                  />
                </div>
              </label>
            </div>

            {mode !== 'generic-loop' && (
              <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>{t.modelFactory}</span>
                <input
                  className="mm-input mm-mono"
                  value={model}
                  onChange={(e) => setModel(e.target.value)}
                />
              </label>
            )}
            {mode !== 'generic-loop' && mode !== 'external-loop' && (
              <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>{t.batchFactory}</span>
                <input
                  className="mm-input mm-mono"
                  value={batch}
                  onChange={(e) => setBatch(e.target.value)}
                />
              </label>
            )}
            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>
                {mode === 'managed-step' || mode === 'manual-step'
                  ? 'Step Callable (--step)'
                  : 'Loop Callable (--loop)'}
              </span>
              <input
                className="mm-input mm-mono"
                value={stepOrLoop}
                onChange={(e) => setStepOrLoop(e.target.value)}
              />
            </label>

            <label style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 12.5 }}>
              <input
                type="checkbox"
                checked={detach}
                onChange={(e) => setDetach(e.target.checked)}
              />
              {t.detachRun}
            </label>

            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', marginTop: 4 }}>
              <button type="button" className="mm-btn" disabled={busy} onClick={() => launch(true)}>
                <Zap size={14} /> {t.startTrial}
              </button>
              <button
                type="button"
                className="mm-btn mm-btn-primary"
                disabled={busy}
                onClick={() => launch(false)}
              >
                <Play size={14} /> {t.startTrain}
              </button>
            </div>

            {lastLaunch && lastLaunch.status !== 'success' && (
              <div style={{ color: 'var(--mm-error)', fontSize: 12 }}>
                [{lastLaunch.diagnostics?.[0]?.code}] {lastLaunch.diagnostics?.[0]?.message}
              </div>
            )}
          </div>
        </div>

        {/* Live SSE Telemetry + Runs Management [Key: j] */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">
              <Activity size={14} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              [j] SSE 实时遥测、运行保留与对比
            </h3>
            <div style={{ display: 'flex', gap: 6 }}>
              {activeRunId && (
                <button type="button" className="mm-btn" onClick={handleKeepRun} title="runs keep">
                  <Bookmark size={13} /> Keep
                </button>
              )}
              <button type="button" className="mm-btn" onClick={onRefreshRuns}>
                <RefreshCw size={13} />
              </button>
            </div>
          </div>

          <div style={{ display: 'flex', gap: 8, marginBottom: 10 }}>
            <select
              className="mm-select mm-mono"
              value={activeRunId ?? ''}
              onChange={(e) => setActiveRunId(e.target.value || null)}
            >
              <option value="">-- Select Run --</option>
              {recentRuns.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.id} · {r.status} ({r.operation})
                </option>
              ))}
            </select>
            {(activeStatus === 'running' || activeStatus === 'stopping') && (
              <>
                <button type="button" className="mm-btn" onClick={() => stopRun(false)}>
                  <Square size={13} /> {t.stopRun}
                </button>
                <button
                  type="button"
                  className="mm-btn mm-btn-danger"
                  onClick={() => stopRun(true)}
                >
                  {t.forceStop}
                </button>
              </>
            )}
          </div>

          {liveProgress.length > 1 && (
            <div style={{ marginBottom: 10 }}>
              <svg
                viewBox="0 0 380 120"
                style={{
                  width: '100%',
                  height: 110,
                  background: 'var(--mm-code-bg)',
                  borderRadius: 6,
                  border: '1px solid var(--mm-rule)',
                }}
              >
                <polyline
                  fill="none"
                  stroke="var(--mm-accent)"
                  strokeWidth="2.2"
                  points={chartPoints}
                />
              </svg>
            </div>
          )}

          {selectedRunDetail && (
            <pre className="mm-code-block mm-mono" style={{ maxHeight: 190 }}>
              {JSON.stringify(
                {
                  status: selectedRunDetail.data?.record?.status,
                  supervisor: selectedRunDetail.data?.record?.supervisor,
                  summary: selectedRunDetail.data?.record?.summary,
                  checkpoint: selectedRunDetail.data?.checkpoint,
                },
                null,
                2,
              )}
            </pre>
          )}
        </div>
      </div>

      {/* Runs Compare, Evaluate & Independent Export */}
      <div className="mm-grid-2">
        <div className="mm-card">
          <div className="mm-card-header">
            <h4 className="mm-card-title">
              <GitCompare size={14} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              双运行输入/权重/指标比对 (runs compare) & 工程包导出 (export)
            </h4>
          </div>
          <div style={{ display: 'flex', gap: 6, marginBottom: 8 }}>
            <select
              className="mm-select mm-mono"
              value={compareRightId}
              onChange={(e) => setCompareRightId(e.target.value)}
            >
              <option value="">-- 选择对比目标 Run --</option>
              {recentRuns.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.id} ({r.status})
                </option>
              ))}
            </select>
            <button
              type="button"
              className="mm-btn mm-btn-primary"
              disabled={busy || !activeRunId || !compareRightId}
              onClick={handleCompareRuns}
            >
              对比
            </button>
          </div>
          <div style={{ display: 'flex', gap: 6 }}>
            <input
              className="mm-input mm-mono"
              value={exportDir}
              onChange={(e) => setExportDir(e.target.value)}
              placeholder="./exported_bundle"
            />
            <button type="button" className="mm-btn" disabled={busy} onClick={handleExportBundle}>
              <PackageOpen size={13} /> 导出工程包
            </button>
          </div>
        </div>

        <div className="mm-card">
          <div className="mm-card-header">
            <h4 className="mm-card-title">
              <Award size={14} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              已保存 Checkpoint 评估 (evaluate)
            </h4>
          </div>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
            <div className="mm-grid-2">
              <input
                className="mm-input mm-mono"
                placeholder="evaluator (module:evaluate)"
                value={evaluator}
                onChange={(e) => setEvaluator(e.target.value)}
              />
              <input
                className="mm-input mm-mono"
                placeholder="data (module:build_data)"
                value={evalData}
                onChange={(e) => setEvalData(e.target.value)}
              />
            </div>
            <button
              type="button"
              className="mm-btn mm-btn-primary"
              disabled={busy || !activeRunId}
              onClick={handleEvaluate}
            >
              评估当前选中运行最新权重
            </button>
          </div>
        </div>
      </div>

      {compareReport && (
        <div className="mm-card">
          <pre className="mm-code-block mm-mono" style={{ maxHeight: 240 }}>
            {JSON.stringify(compareReport, null, 2)}
          </pre>
        </div>
      )}
    </div>
  );
};
