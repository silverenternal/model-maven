import React, { useCallback, useEffect, useState } from 'react';
import { Tag, ShieldCheck, Plus, Trash2, Play, RefreshCw } from 'lucide-react';
import { executeAction, type CliReport } from '../api';
import { soundEngine } from '../engine/soundEngine';

interface Props {
  defaultModel: string;
  defaultBatch: string;
  variant: string;
}

export const SupervisionPanel: React.FC<Props> = ({ defaultModel, defaultBatch, variant }) => {
  const [marksReport, setMarksReport] = useState<CliReport | null>(null);
  const [rulesReport, setRulesReport] = useState<CliReport | null>(null);
  const [previewReport, setPreviewReport] = useState<CliReport | null>(null);

  const [path, setPath] = useState('model');
  const [port, setPort] = useState('outputs.0');
  const [role, setRole] = useState('logits');
  const [meaning, setMeaning] = useState('Class prediction logits');

  const [selectedMarkId, setSelectedMarkId] = useState('');
  const [ruleKind, setRuleKind] = useState<'finite' | 'range' | 'batch-alignment'>('finite');
  const [ruleMode, setRuleMode] = useState<'observe' | 'require' | 'penalty'>('require');
  const [minVal, setMinVal] = useState('-10');
  const [maxVal, setMaxVal] = useState('10');
  const [weightVal, setWeightVal] = useState('0.1');
  const [busy, setBusy] = useState(false);

  const loadState = useCallback(async () => {
    setBusy(true);
    try {
      const [m, r] = await Promise.all([
        executeAction({
          kind: 'marks_list',
          model: defaultModel || undefined,
          variant: variant || undefined,
        }),
        executeAction({ kind: 'supervise_rules' }),
      ]);
      setMarksReport(m);
      setRulesReport(r);
      const firstId = m.data?.marks?.[0]?.id;
      if (firstId && !selectedMarkId) setSelectedMarkId(firstId);
    } finally {
      setBusy(false);
    }
  }, [defaultModel, variant, selectedMarkId]);

  useEffect(() => {
    loadState();
  }, [loadState]);

  const handleAddMark = async () => {
    if (!path.trim() || !port.trim() || !role.trim() || !meaning.trim()) return;
    setBusy(true);
    try {
      const rep = await executeAction({
        kind: 'mark_port',
        path: path.trim(),
        port: port.trim(),
        role: role.trim(),
        meaning: meaning.trim(),
        model: defaultModel || undefined,
        batch: defaultBatch || undefined,
        variant: variant || undefined,
      });
      setPreviewReport(rep);
      soundEngine.playActionStatus(rep.status === 'success');
      if (rep.status === 'success') loadState();
    } finally {
      setBusy(false);
    }
  };

  const handleRemoveMark = async (id: string) => {
    setBusy(true);
    try {
      await executeAction({ kind: 'unmark_port', mark_id: id });
      loadState();
    } finally {
      setBusy(false);
    }
  };

  const handleAddRule = async () => {
    if (!selectedMarkId.trim()) return;
    setBusy(true);
    try {
      const rep = await executeAction({
        kind: 'supervise_rule_add',
        mark_id: selectedMarkId.trim(),
        rule_kind: ruleKind,
        rule_mode: ruleMode,
        min: ruleKind === 'range' ? Number(minVal) : undefined,
        max: ruleKind === 'range' ? Number(maxVal) : undefined,
        weight: ruleMode === 'penalty' ? Number(weightVal) : undefined,
      });
      setPreviewReport(rep);
      soundEngine.playActionStatus(rep.status === 'success');
      if (rep.status === 'success') loadState();
    } finally {
      setBusy(false);
    }
  };

  const handleRemoveRule = async (id: string) => {
    setBusy(true);
    try {
      await executeAction({ kind: 'supervise_rule_remove', rule_id: id });
      loadState();
    } finally {
      setBusy(false);
    }
  };

  const handlePreviewSupervision = async () => {
    setBusy(true);
    try {
      const rep = await executeAction({
        kind: 'supervise_preview',
        model: defaultModel || undefined,
        batch: defaultBatch || undefined,
        variant: variant || undefined,
      });
      setPreviewReport(rep);
      soundEngine.playActionStatus(rep.status === 'success');
    } finally {
      setBusy(false);
    }
  };

  const marks: any[] = marksReport?.data?.marks || [];
  const rules: any[] = rulesReport?.data?.rules || [];

  return (
    <div className="mm-page t-panel-enter">
      <div className="mm-grid-2">
        {/* Semantic Port Marks [Key: t] */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">
              <Tag size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              [t] 人工语义端口标记 (Semantic Marks)
            </h3>
            <button type="button" className="mm-btn" disabled={busy} onClick={loadState}>
              <RefreshCw size={13} />
            </button>
          </div>

          {marks.length > 0 ? (
            <table className="mm-table mm-mono" style={{ marginBottom: 10 }}>
              <thead>
                <tr>
                  <th>ID</th>
                  <th>Path · Port</th>
                  <th>Role</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {marks.map((m: any) => (
                  <tr
                    key={m.id}
                    style={{ cursor: 'pointer' }}
                    onClick={() => setSelectedMarkId(m.id)}
                  >
                    <td>{m.id}</td>
                    <td>
                      {m.path} · {m.port}
                    </td>
                    <td>{m.role}</td>
                    <td>
                      <button
                        type="button"
                        className="mm-btn mm-btn-danger"
                        onClick={(e) => {
                          e.stopPropagation();
                          handleRemoveMark(m.id);
                        }}
                      >
                        <Trash2 size={12} />
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          ) : (
            <div style={{ color: 'var(--mm-secondary)', fontSize: 12.2, marginBottom: 10 }}>
              尚未绑定人工语义标记。输入真实前向路径与端口即可锚定。
            </div>
          )}

          <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
            <div className="mm-grid-2">
              <input
                className="mm-input mm-mono"
                placeholder="模块树路径 (如 model.head)"
                value={path}
                onChange={(e) => setPath(e.target.value)}
              />
              <input
                className="mm-input mm-mono"
                placeholder="端口路径 (如 outputs.0)"
                value={port}
                onChange={(e) => setPort(e.target.value)}
              />
            </div>
            <div className="mm-grid-2">
              <input
                className="mm-input mm-mono"
                placeholder="角色 (如 logits / embedding)"
                value={role}
                onChange={(e) => setRole(e.target.value)}
              />
              <input
                className="mm-input"
                placeholder="简短语义说明"
                value={meaning}
                onChange={(e) => setMeaning(e.target.value)}
              />
            </div>
            <button type="button" className="mm-btn mm-btn-primary" disabled={busy} onClick={handleAddMark}>
              <Plus size={13} /> 探测并保存语义标记 (model mark)
            </button>
          </div>
        </div>

        {/* Supervision Rules [Key: d] */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">
              <ShieldCheck size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              [d] 监督约束与可微惩罚规则 (Supervision Rules)
            </h3>
            <button type="button" className="mm-btn mm-btn-primary" disabled={busy} onClick={handlePreviewSupervision}>
              <Play size={13} /> 只读前向校验
            </button>
          </div>

          {rules.length > 0 ? (
            <table className="mm-table mm-mono" style={{ marginBottom: 10 }}>
              <thead>
                <tr>
                  <th>Rule ID</th>
                  <th>Mark</th>
                  <th>Kind / Mode</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {rules.map((r: any) => (
                  <tr key={r.id}>
                    <td>{r.id}</td>
                    <td>{r.mark}</td>
                    <td>
                      {r.kind} · {r.mode}
                    </td>
                    <td>
                      <button
                        type="button"
                        className="mm-btn mm-btn-danger"
                        onClick={() => handleRemoveRule(r.id)}
                      >
                        <Trash2 size={12} />
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          ) : (
            <div style={{ color: 'var(--mm-secondary)', fontSize: 12.2, marginBottom: 10 }}>
              当前没有监督规则。支持 finite、range 与 batch-alignment 约束。
            </div>
          )}

          <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
            <div className="mm-grid-2">
              <input
                className="mm-input mm-mono"
                placeholder="目标 Mark ID"
                value={selectedMarkId}
                onChange={(e) => setSelectedMarkId(e.target.value)}
              />
              <div style={{ display: 'flex', gap: 6 }}>
                <select
                  className="mm-select mm-mono"
                  value={ruleKind}
                  onChange={(e) => setRuleKind(e.target.value as any)}
                >
                  <option value="finite">finite (无 NaN/Inf)</option>
                  <option value="range">range (数值区间)</option>
                  <option value="batch-alignment">batch-alignment</option>
                </select>
                <select
                  className="mm-select mm-mono"
                  value={ruleMode}
                  onChange={(e) => setRuleMode(e.target.value as any)}
                >
                  <option value="observe">observe</option>
                  <option value="require">require</option>
                  <option value="penalty">penalty</option>
                </select>
              </div>
            </div>
            {ruleKind === 'range' && (
              <div className="mm-grid-2">
                <input
                  className="mm-input mm-mono"
                  placeholder="min"
                  value={minVal}
                  onChange={(e) => setMinVal(e.target.value)}
                />
                <input
                  className="mm-input mm-mono"
                  placeholder="max"
                  value={maxVal}
                  onChange={(e) => setMaxVal(e.target.value)}
                />
              </div>
            )}
            {ruleMode === 'penalty' && (
              <input
                className="mm-input mm-mono"
                placeholder="Penalty weight (> 0)"
                value={weightVal}
                onChange={(e) => setWeightVal(e.target.value)}
              />
            )}
            <button type="button" className="mm-btn mm-btn-primary" disabled={busy} onClick={handleAddRule}>
              <Plus size={13} /> 添加监督规则 (rule add)
            </button>
          </div>
        </div>
      </div>

      {previewReport && (
        <div className="mm-card">
          <div className="mm-card-header">
            <h4 className="mm-card-title">监督预览与标记回执 ({previewReport.operation})</h4>
            <span className={`mm-pill ${previewReport.status === 'success' ? 'mm-pill-ok' : 'mm-pill-err'}`}>
              {previewReport.status}
            </span>
          </div>
          <pre className="mm-code-block mm-mono" style={{ maxHeight: 230 }}>
            {JSON.stringify(previewReport, null, 2)}
          </pre>
        </div>
      )}
    </div>
  );
};
