import React, { useState } from 'react';
import { Sparkles, FolderPlus, Layers, X, CheckCircle2 } from 'lucide-react';
import { executeAction, type CliReport } from '../api';
import { soundEngine } from '../engine/soundEngine';

export type ScaffoldTab = 'init' | 'classification' | 'custom';

interface Props {
  open: boolean;
  initialTab: ScaffoldTab;
  defaultModel: string;
  defaultBatch: string;
  discoveredFactories: string[];
  onClose: () => void;
  onSuccess: () => void;
}

export const ScaffoldInitModal: React.FC<Props> = ({
  open,
  initialTab,
  defaultModel,
  defaultBatch,
  discoveredFactories,
  onClose,
  onSuccess,
}) => {
  const [tab, setTab] = useState<ScaffoldTab>(initialTab);
  const [model, setModel] = useState(defaultModel);
  const [batch, setBatch] = useState(defaultBatch);

  // Classification preset create [Key: b]
  const [preset, setPreset] = useState<'tiny-cnn' | 'resnet18'>('tiny-cnn');
  const [dataDir, setDataDir] = useState('./data/images');

  // Custom multi-input scaffold [Key: m]
  const [customInputs, setCustomInputs] = useState('image=3,32,32\ntext:int64=16');
  const [customOutputs, setCustomOutputs] = useState('logits=10:ce');

  const [previewReport, setPreviewReport] = useState<CliReport | null>(null);
  const [busy, setBusy] = useState(false);

  React.useEffect(() => {
    setTab(initialTab);
    setPreviewReport(null);
  }, [initialTab, open]);

  if (!open) return null;

  const handleInitSave = async (dryRun: boolean) => {
    setBusy(true);
    try {
      const rep = await executeAction({
        kind: 'init',
        model: model.trim() || undefined,
        batch: batch.trim() || undefined,
        dry_run: dryRun,
      });
      setPreviewReport(rep);
      soundEngine.playActionStatus(rep.status === 'success');
      if (!dryRun && rep.status === 'success') onSuccess();
    } finally {
      setBusy(false);
    }
  };

  const handleClassification = async (apply: boolean) => {
    setBusy(true);
    try {
      const planRev = previewReport?.data?.plan_revision;
      const rep = await executeAction({
        kind: 'create_preset',
        preset,
        data_dir: dataDir.trim(),
        apply,
        if_plan: apply && typeof planRev === 'string' ? planRev : undefined,
      });
      setPreviewReport(rep);
      soundEngine.playActionStatus(rep.status === 'success');
      if (apply && rep.status === 'success') onSuccess();
    } finally {
      setBusy(false);
    }
  };

  const handleCustomScaffold = async (apply: boolean) => {
    setBusy(true);
    try {
      const planRev = previewReport?.data?.plan_revision;
      const inputs = customInputs
        .split('\n')
        .map((s) => s.trim())
        .filter(Boolean);
      const outputs = customOutputs
        .split('\n')
        .map((s) => s.trim())
        .filter(Boolean);
      const rep = await executeAction({
        kind: 'scaffold_custom',
        inputs,
        outputs,
        apply,
        if_plan: apply && typeof planRev === 'string' ? planRev : undefined,
      });
      setPreviewReport(rep);
      soundEngine.playActionStatus(rep.status === 'success');
      if (apply && rep.status === 'success') onSuccess();
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="mm-backdrop" onClick={onClose}>
      <div
        className="mm-palette t-panel-enter"
        style={{ width: 'min(720px, 94vw)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          style={{
            padding: '12px 16px',
            borderBottom: '1px solid var(--mm-rule)',
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
          }}
        >
          <div className="mm-segmented">
            <button
              type="button"
              className={`mm-seg-btn ${tab === 'init' ? 'active' : ''}`}
              onClick={() => {
                setTab('init');
                setPreviewReport(null);
              }}
            >
              <FolderPlus size={13} /> [n] 接入现有模型 (Init)
            </button>
            <button
              type="button"
              className={`mm-seg-btn ${tab === 'classification' ? 'active' : ''}`}
              onClick={() => {
                setTab('classification');
                setPreviewReport(null);
              }}
            >
              <Layers size={13} /> [b] 分类预设创建 (Create)
            </button>
            <button
              type="button"
              className={`mm-seg-btn ${tab === 'custom' ? 'active' : ''}`}
              onClick={() => {
                setTab('custom');
                setPreviewReport(null);
              }}
            >
              <Sparkles size={13} /> [m] 多输入自定义骨架 (Scaffold)
            </button>
          </div>
          <button type="button" className="mm-btn" onClick={onClose}>
            <X size={13} />
          </button>
        </div>

        <div style={{ padding: 16, overflowY: 'auto', display: 'flex', flexDirection: 'column', gap: 12 }}>
          {tab === 'init' && (
            <>
              <label>
                <div style={{ fontSize: 12, color: 'var(--mm-secondary)', marginBottom: 4 }}>
                  模型工厂入口 (--model module:callable)
                </div>
                <input
                  className="mm-input mm-mono"
                  list="mm-init-factories"
                  placeholder="examples.models:build_classifier"
                  value={model}
                  onChange={(e) => setModel(e.target.value)}
                />
                <datalist id="mm-init-factories">
                  {discoveredFactories.map((f) => (
                    <option key={f} value={f} />
                  ))}
                </datalist>
              </label>
              <label>
                <div style={{ fontSize: 12, color: 'var(--mm-secondary)', marginBottom: 4 }}>
                  代表性批次入口 (--batch module:callable)
                </div>
                <input
                  className="mm-input mm-mono"
                  placeholder="examples.models:example_batch"
                  value={batch}
                  onChange={(e) => setBatch(e.target.value)}
                />
              </label>
              <div style={{ display: 'flex', gap: 8 }}>
                <button
                  type="button"
                  className="mm-btn"
                  disabled={busy}
                  onClick={() => handleInitSave(true)}
                >
                  预览绑定 (--dry-run)
                </button>
                <button
                  type="button"
                  className="mm-btn mm-btn-primary"
                  disabled={busy}
                  onClick={() => handleInitSave(false)}
                >
                  <CheckCircle2 size={13} /> 保存到项目配置
                </button>
              </div>
            </>
          )}

          {tab === 'classification' && (
            <>
              <div className="mm-grid-2">
                <label>
                  <div style={{ fontSize: 12, color: 'var(--mm-secondary)', marginBottom: 4 }}>
                    分类模型预设 (--preset)
                  </div>
                  <select
                    className="mm-select mm-mono"
                    value={preset}
                    onChange={(e) => setPreset(e.target.value as 'tiny-cnn' | 'resnet18')}
                  >
                    <option value="tiny-cnn">tiny-cnn (轻量卷积)</option>
                    <option value="resnet18">resnet18 (残差网络)</option>
                  </select>
                </label>
                <label>
                  <div style={{ fontSize: 12, color: 'var(--mm-secondary)', marginBottom: 4 }}>
                    按类别分目录的图像根目录 (--data)
                  </div>
                  <input
                    className="mm-input mm-mono"
                    value={dataDir}
                    onChange={(e) => setDataDir(e.target.value)}
                  />
                </label>
              </div>
              <div style={{ display: 'flex', gap: 8 }}>
                <button
                  type="button"
                  className="mm-btn"
                  disabled={busy}
                  onClick={() => handleClassification(false)}
                >
                  1. 生成预览计划
                </button>
                {previewReport?.data?.plan_revision && (
                  <button
                    type="button"
                    className="mm-btn mm-btn-primary"
                    disabled={busy}
                    onClick={() => handleClassification(true)}
                  >
                    2. 确认创建 (--apply --if-plan)
                  </button>
                )}
              </div>
            </>
          )}

          {tab === 'custom' && (
            <>
              <div className="mm-grid-2">
                <label>
                  <div style={{ fontSize: 12, color: 'var(--mm-secondary)', marginBottom: 4 }}>
                    具名输入列表 (每行一条 NAME[:DTYPE]=DIM,DIM)
                  </div>
                  <textarea
                    rows={3}
                    className="mm-textarea mm-mono"
                    value={customInputs}
                    onChange={(e) => setCustomInputs(e.target.value)}
                  />
                </label>
                <label>
                  <div style={{ fontSize: 12, color: 'var(--mm-secondary)', marginBottom: 4 }}>
                    具名输出头与损失 (NAME=FEATURES[:mse|ce])
                  </div>
                  <textarea
                    rows={3}
                    className="mm-textarea mm-mono"
                    value={customOutputs}
                    onChange={(e) => setCustomOutputs(e.target.value)}
                  />
                </label>
              </div>
              <div style={{ display: 'flex', gap: 8 }}>
                <button
                  type="button"
                  className="mm-btn"
                  disabled={busy}
                  onClick={() => handleCustomScaffold(false)}
                >
                  1. 预览多输入骨架计划
                </button>
                {previewReport?.data?.plan_revision && (
                  <button
                    type="button"
                    className="mm-btn mm-btn-primary"
                    disabled={busy}
                    onClick={() => handleCustomScaffold(true)}
                  >
                    2. 确认生成 (--write-recipe --apply)
                  </button>
                )}
              </div>
            </>
          )}

          {previewReport && (
            <pre className="mm-code-block mm-mono" style={{ maxHeight: 240 }}>
              {JSON.stringify(previewReport, null, 2)}
            </pre>
          )}
        </div>
      </div>
    </div>
  );
};
