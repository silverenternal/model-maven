import React, { useCallback, useEffect, useState } from 'react';
import { Eye, Sliders, Plus, Trash2, Search } from 'lucide-react';
import { buildArtifactUrl, executeAction, executeCliArgv, type CliReport } from '../api';
import { soundEngine } from '../engine/soundEngine';

interface Props {
  defaultBatch: string;
}

export const DataAugmentPanel: React.FC<Props> = ({ defaultBatch }) => {
  const [batchOrDataset, setBatchOrDataset] = useState(defaultBatch);
  const [sourceMode, setSourceMode] = useState<'batch' | 'dataset'>('batch');
  const [split, setSplit] = useState<'train' | 'eval'>('train');
  const [previewReport, setPreviewReport] = useState<CliReport | null>(null);

  const [presetQuery, setPresetQuery] = useState('');
  const [presetsReport, setPresetsReport] = useState<CliReport | null>(null);

  const [augmentReport, setAugmentReport] = useState<CliReport | null>(null);
  const [newAugKind, setNewAugKind] = useState('RandomHorizontalFlip');
  const [newAugId, setNewAugId] = useState('flip_1');
  const [busy, setBusy] = useState(false);

  const loadPresetsAndAugment = useCallback(async () => {
    const [pr, aug] = await Promise.all([
      executeAction({ kind: 'data_presets', query: presetQuery || undefined }),
      executeAction({ kind: 'augment_list', split }),
    ]);
    setPresetsReport(pr);
    setAugmentReport(aug);
  }, [presetQuery, split]);

  useEffect(() => {
    loadPresetsAndAugment();
  }, [loadPresetsAndAugment]);

  const runDataPreview = async () => {
    setBusy(true);
    try {
      const rep = await executeAction({
        kind: 'data_preview',
        ...(sourceMode === 'dataset'
          ? { dataset: batchOrDataset.trim() || undefined }
          : { batch: batchOrDataset.trim() || undefined }),
        split,
      });
      setPreviewReport(rep);
      soundEngine.playActionStatus(rep.status === 'success');
    } finally {
      setBusy(false);
    }
  };

  const addAugmentStep = async () => {
    if (!newAugId.trim()) return;
    setBusy(true);
    try {
      const rep = await executeCliArgv([
        'augment',
        'add',
        newAugKind,
        '--split',
        split,
        '--id',
        newAugId.trim(),
      ]);
      soundEngine.playActionStatus(rep.status === 'success');
      loadPresetsAndAugment();
    } finally {
      setBusy(false);
    }
  };

  const removeAugmentStep = async (id: string) => {
    setBusy(true);
    try {
      await executeCliArgv(['augment', 'remove', id, '--split', split]);
      loadPresetsAndAugment();
    } finally {
      setBusy(false);
    }
  };

  const htmlArtifact =
    previewReport?.data?.html_path ||
    previewReport?.data?.artifact_path ||
    previewReport?.data?.preview_html;
  const augSteps: any[] = augmentReport?.data?.steps || [];
  const presets: any[] = presetsReport?.data?.presets || [];

  return (
    <div className="mm-page t-panel-enter">
      <div className="mm-grid-2">
        {/* Data Sample Preview [Key: 7 / x] */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">
              <Eye size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              [x / 7] 真实数据样本可追溯预览 (Data Preview)
            </h3>
          </div>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            <div style={{ display: 'flex', gap: 6 }}>
              <select
                className="mm-select"
                style={{ width: 130 }}
                value={sourceMode}
                onChange={(e) => setSourceMode(e.target.value as 'batch' | 'dataset')}
              >
                <option value="batch">--batch</option>
                <option value="dataset">--dataset</option>
              </select>
              <input
                className="mm-input mm-mono"
                placeholder="project.data:example_batch"
                value={batchOrDataset}
                onChange={(e) => setBatchOrDataset(e.target.value)}
              />
              <button
                type="button"
                className="mm-btn mm-btn-primary"
                disabled={busy}
                onClick={runDataPreview}
              >
                采样预览
              </button>
            </div>

            {typeof htmlArtifact === 'string' && (
              <iframe
                title="Data Preview Artifact"
                src={buildArtifactUrl(htmlArtifact)}
                style={{
                  width: '100%',
                  height: 260,
                  border: '1px solid var(--mm-rule)',
                  borderRadius: 6,
                  background: '#fff',
                }}
              />
            )}

            {previewReport && (
              <pre className="mm-code-block mm-mono" style={{ maxHeight: 200 }}>
                {JSON.stringify(previewReport.data || previewReport, null, 2)}
              </pre>
            )}
          </div>
        </div>

        {/* Ordered Train/Eval Augment Pipeline */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">
              <Sliders size={15} style={{ verticalAlign: 'middle', marginRight: 6 }} />
              有序数据增强流水线 (Augment Pipeline)
            </h3>
            <div className="mm-segmented">
              <button
                type="button"
                className={`mm-seg-btn ${split === 'train' ? 'active' : ''}`}
                onClick={() => setSplit('train')}
              >
                train
              </button>
              <button
                type="button"
                className={`mm-seg-btn ${split === 'eval' ? 'active' : ''}`}
                onClick={() => setSplit('eval')}
              >
                eval
              </button>
            </div>
          </div>

          {augSteps.length > 0 ? (
            <table className="mm-table mm-mono" style={{ marginBottom: 10 }}>
              <thead>
                <tr>
                  <th>ID</th>
                  <th>Transform</th>
                  <th>Target</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {augSteps.map((st: any) => (
                  <tr key={st.id}>
                    <td>{st.id}</td>
                    <td>{st.kind}</td>
                    <td>{st.target || 'auto'}</td>
                    <td>
                      <button
                        type="button"
                        className="mm-btn mm-btn-danger"
                        onClick={() => removeAugmentStep(st.id)}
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
              当前 {split} 切分未配置额外变换步骤。
            </div>
          )}

          <div style={{ display: 'flex', gap: 6 }}>
            <select
              className="mm-select mm-mono"
              value={newAugKind}
              onChange={(e) => setNewAugKind(e.target.value)}
            >
              <option value="RandomHorizontalFlip">RandomHorizontalFlip</option>
              <option value="Resize">Resize</option>
              <option value="RandomResizedCrop">RandomResizedCrop</option>
              <option value="ToTensor">ToTensor</option>
              <option value="Normalize">Normalize</option>
            </select>
            <input
              className="mm-input mm-mono"
              placeholder="step_id"
              value={newAugId}
              onChange={(e) => setNewAugId(e.target.value)}
            />
            <button type="button" className="mm-btn mm-btn-primary" disabled={busy} onClick={addAugmentStep}>
              <Plus size={13} /> 添加
            </button>
          </div>
        </div>
      </div>

      {/* Offline Built-in Presets Catalog */}
      <div className="mm-card">
        <div className="mm-card-header">
          <h4 className="mm-card-title">内置离线模型预设目录 (data presets)</h4>
          <div style={{ display: 'flex', gap: 6, width: 260 }}>
            <input
              className="mm-input mm-mono"
              placeholder="筛选预设..."
              value={presetQuery}
              onChange={(e) => setPresetQuery(e.target.value)}
            />
            <button type="button" className="mm-btn" onClick={loadPresetsAndAugment}>
              <Search size={13} />
            </button>
          </div>
        </div>
        {presets.length > 0 ? (
          <table className="mm-table mm-mono">
            <thead>
              <tr>
                <th>Preset</th>
                <th>Task</th>
                <th>Summary</th>
              </tr>
            </thead>
            <tbody>
              {presets.map((p: any, idx: number) => (
                <tr key={idx}>
                  <td>{p.id || p.name}</td>
                  <td>{p.task || '-'}</td>
                  <td>{p.description || p.summary || JSON.stringify(p)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <pre className="mm-code-block mm-mono" style={{ maxHeight: 150 }}>
            {JSON.stringify(presetsReport?.data || {}, null, 2)}
          </pre>
        )}
      </div>
    </div>
  );
};
