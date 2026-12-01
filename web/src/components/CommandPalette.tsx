import React, { useEffect, useMemo, useState } from 'react';
import { Terminal, Search, X, Play } from 'lucide-react';
import { executeCliArgv, type CliReport } from '../api';
import { soundEngine } from '../engine/soundEngine';

export interface WorkbenchCommandItem {
  id: string;
  key: string;
  title: string;
  cliHint: string;
  onTrigger: () => void;
}

interface Props {
  open: boolean;
  commands: WorkbenchCommandItem[];
  variant: string;
  onClose: () => void;
  onReportGenerated: (report: CliReport) => void;
}

export const CommandPalette: React.FC<Props> = ({
  open,
  commands,
  variant,
  onClose,
  onReportGenerated,
}) => {
  const [query, setQuery] = useState('');
  const [rawCliInput, setRawCliInput] = useState('');
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return commands;
    return commands.filter(
      (c) =>
        c.title.toLowerCase().includes(q) ||
        c.cliHint.toLowerCase().includes(q) ||
        c.key.toLowerCase() === q,
    );
  }, [commands, query]);

  const runDirectCli = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = rawCliInput.trim().replace(/^m-model\s+/, '');
    if (!trimmed) return;
    setBusy(true);
    try {
      const tokens = trimmed.match(/(?:[^\s"]+|"[^"]*")+/g)?.map((t) => t.replace(/^"|"$/g, '')) || [];
      const rep = await executeCliArgv(tokens, variant || undefined);
      soundEngine.playActionStatus(rep.status === 'success');
      onReportGenerated(rep);
      onClose();
    } finally {
      setBusy(false);
    }
  };

  if (!open) return null;

  return (
    <div className="mm-backdrop" onClick={onClose}>
      <div
        className="mm-palette t-panel-enter"
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-label="CLI 28-Key Command Palette"
      >
        <div
          style={{
            padding: '10px 14px',
            borderBottom: '1px solid var(--mm-rule)',
            display: 'flex',
            alignItems: 'center',
            gap: 10,
          }}
        >
          <Search size={15} style={{ color: 'var(--mm-accent)' }} />
          <input
            autoFocus
            className="mm-input"
            style={{ border: 'none', background: 'transparent', fontSize: 13.5 }}
            placeholder="搜索 CLI 28 项工作台能力（如 Probe, Matrix, Anatomy, Supervision, Undo...）"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <button type="button" className="mm-btn" onClick={onClose}>
            <X size={13} /> Esc
          </button>
        </div>

        <div className="mm-palette-list">
          {filtered.map((cmd) => (
            <button
              key={cmd.id}
              type="button"
              className="mm-palette-item"
              onClick={() => {
                soundEngine.playFocusSlice(512);
                cmd.onTrigger();
                onClose();
              }}
            >
              <div>
                <div style={{ fontWeight: 600, fontSize: 13 }}>{cmd.title}</div>
                <div className="mm-mono" style={{ fontSize: 11, color: 'var(--mm-secondary)' }}>
                  {cmd.cliHint}
                </div>
              </div>
              <span className="mm-kbd mm-mono">{cmd.key}</span>
            </button>
          ))}
        </div>

        <form
          onSubmit={runDirectCli}
          style={{
            padding: '10px 14px',
            borderTop: '1px solid var(--mm-rule)',
            background: 'var(--mm-code-bg)',
            display: 'flex',
            alignItems: 'center',
            gap: 8,
          }}
        >
          <Terminal size={14} style={{ color: 'var(--mm-accent)', flexShrink: 0 }} />
          <input
            className="mm-input mm-mono"
            placeholder="直接执行任意非交互子命令，如: layer list --type Linear 或 data presets resnet"
            value={rawCliInput}
            onChange={(e) => setRawCliInput(e.target.value)}
          />
          <button type="button" className="mm-btn mm-btn-primary" disabled={busy} onClick={runDirectCli}>
            <Play size={13} /> Run
          </button>
        </form>
      </div>
    </div>
  );
};

export const LastReportDrawer: React.FC<{
  report: CliReport | null;
  open: boolean;
  onClose: () => void;
}> = ({ report, open, onClose }) => {
  if (!open) return null;
  return (
    <div className="mm-backdrop" onClick={onClose}>
      <div
        className="mm-palette t-drawer-enter"
        style={{ width: 'min(780px, 94vw)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          style={{
            padding: '10px 14px',
            borderBottom: '1px solid var(--mm-rule)',
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
          }}
        >
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <strong>CLI Protocol v1 Last Report [Key: 4]</strong>
            {report && (
              <span className={`mm-pill ${report.status === 'success' ? 'mm-pill-ok' : 'mm-pill-err'}`}>
                {report.operation} · {report.status}
              </span>
            )}
          </div>
          <button type="button" className="mm-btn" onClick={onClose}>
            <X size={13} /> 关闭
          </button>
        </div>
        <div style={{ padding: 14, overflow: 'auto', maxHeight: '68vh' }}>
          {report ? (
            <pre className="mm-code-block mm-mono">{JSON.stringify(report, null, 2)}</pre>
          ) : (
            <div style={{ color: 'var(--mm-secondary)' }}>暂无已记录的 CLI 协议回执。</div>
          )}
        </div>
      </div>
    </div>
  );
};
