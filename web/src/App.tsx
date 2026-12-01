import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Boxes,
  Stethoscope,
  Activity,
  Cpu,
  Sun,
  Moon,
  Languages,
  RefreshCw,
  Puzzle,
  Eye,
  ShieldCheck,
  Volume2,
  VolumeX,
  Sparkles,
  Command,
  FileJson,
  FolderPlus,
} from 'lucide-react';
import {
  COPY,
  cycleLang,
  detectLang,
  type Lang,
  type WorkbenchStyle,
} from './i18n';
import {
  fetchDoctor,
  fetchWorkspace,
  subscribeLastReport,
  type CliReport,
  type WorkspaceBootstrap,
} from './api';
import { soundEngine } from './engine/soundEngine';
import { WelcomeGate } from './components/WelcomeGate';
import { GraphStudio } from './components/GraphStudio';
import { ProbeRepairPanel } from './components/ProbeRepairPanel';
import { AssemblyComponentsPanel } from './components/AssemblyComponentsPanel';
import { DataAugmentPanel } from './components/DataAugmentPanel';
import { SupervisionPanel } from './components/SupervisionPanel';
import { TrainingRunsPanel } from './components/TrainingRunsPanel';
import { DoctorEnvPanel } from './components/DoctorEnvPanel';
import {
  CommandPalette,
  LastReportDrawer,
  type WorkbenchCommandItem,
} from './components/CommandPalette';
import { ScaffoldInitModal, type ScaffoldTab } from './components/ScaffoldInitModal';

type TabId =
  | 'graph'
  | 'probe'
  | 'assembly'
  | 'data'
  | 'supervision'
  | 'train'
  | 'doctor';

export const App: React.FC = () => {
  const [welcomeOpen, setWelcomeOpen] = useState<boolean>(true);
  const [tab, setTab] = useState<TabId>('graph');
  const [lang, setLang] = useState<Lang>(detectLang);
  const [theme, setTheme] = useState<'dark' | 'light'>(() =>
    localStorage.getItem('mm_theme') === 'light' ? 'light' : 'dark',
  );
  const [wbStyle, setWbStyle] = useState<WorkbenchStyle>(() => {
    const saved = localStorage.getItem('mm_style');
    return saved === 'compact' || saved === 'story' ? saved : 'default';
  });
  const [motionEnabled, setMotionEnabled] = useState<boolean>(() =>
    localStorage.getItem('mm_motion') !== 'off',
  );
  const [soundOn, setSoundOn] = useState<boolean>(() => soundEngine.isEnabled());

  const [workspace, setWorkspace] = useState<WorkspaceBootstrap | null>(null);
  const [doctor, setDoctor] = useState<CliReport | null>(null);
  const [discoveredFactories, setDiscoveredFactories] = useState<string[]>([]);
  const [variant, setVariant] = useState<string>('');
  const [inspectedModules, setInspectedModules] = useState<any[]>([]);
  const [errorBanner, setErrorBanner] = useState<string | null>(null);

  // Modals & Drawers
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [lastReportOpen, setLastReportOpen] = useState(false);
  const [lastReport, setLastReport] = useState<CliReport | null>(null);
  const [scaffoldOpen, setScaffoldOpen] = useState(false);
  const [scaffoldTab, setScaffoldTab] = useState<ScaffoldTab>('init');
  const [probeTargetMode, setProbeTargetMode] = useState<'variant' | 'source'>('variant');
  const [probeFocusPath, setProbeFocusPath] = useState<string>('');

  useEffect(() => {
    return subscribeLastReport((rep) => setLastReport(rep));
  }, []);

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    localStorage.setItem('mm_theme', theme);
  }, [theme]);

  useEffect(() => {
    document.documentElement.setAttribute('data-style', wbStyle);
    localStorage.setItem('mm_style', wbStyle);
    soundEngine.setStyle(wbStyle);
  }, [wbStyle]);

  useEffect(() => {
    document.documentElement.setAttribute('data-motion', motionEnabled ? 'on' : 'off');
    localStorage.setItem('mm_motion', motionEnabled ? 'on' : 'off');
  }, [motionEnabled]);

  useEffect(() => {
    localStorage.setItem('mm_lang', lang);
  }, [lang]);

  const reloadAll = useCallback(async () => {
    setErrorBanner(null);
    try {
      const ws = await fetchWorkspace();
      setWorkspace(ws);
      const doc = await fetchDoctor();
      setDoctor(doc.doctor);
      const cands: any[] =
        doc.discovered?.data?.candidates || doc.discovered?.data?.entrypoints || [];
      const names = cands
        .map((c) => (typeof c === 'string' ? c : c?.entrypoint || c?.id))
        .filter((x): x is string => typeof x === 'string');
      setDiscoveredFactories(names);
    } catch (err: any) {
      setErrorBanner(err.message || 'Failed to connect to local Model-Maven server');
    }
  }, []);

  useEffect(() => {
    reloadAll();
  }, [reloadAll]);

  const handleToggleSound = async () => {
    const next = await soundEngine.toggle();
    setSoundOn(next);
  };

  const openScaffold = (mode: ScaffoldTab) => {
    setScaffoldTab(mode);
    setScaffoldOpen(true);
  };

  // Full 28 CLI Workbench Keybindings (matching model-maven-tui/src/workbench.rs DEFAULT_BINDINGS)
  const commands = useMemo<WorkbenchCommandItem[]>(
    () => [
      {
        id: 'inspect',
        key: '1',
        title: 'Inspect · 模型结构与参数检查',
        cliHint: 'm-model model inspect',
        onTrigger: () => setTab('probe'),
      },
      {
        id: 'probe',
        key: '2',
        title: 'Probe · 真实批次前向诊断与断点溯源',
        cliHint: 'm-model model probe',
        onTrigger: () => setTab('probe'),
      },
      {
        id: 'doctor',
        key: '3',
        title: 'Doctor · Python / PyTorch 能力矩阵',
        cliHint: 'm-model doctor',
        onTrigger: () => setTab('doctor'),
      },
      {
        id: 'last_report',
        key: '4',
        title: 'Last Report · 查看最近一次 CLI 协议 JSON 回执',
        cliHint: 'Protocol v1 Report Snapshot',
        onTrigger: () => setLastReportOpen(true),
      },
      {
        id: 'details',
        key: '5',
        title: 'Details · 3D 算子切片材质与颗粒纹理面板',
        cliHint: 'm-model layer show',
        onTrigger: () => setTab('graph'),
      },
      {
        id: 'structure',
        key: '6',
        title: 'Structure · 切换至 3D 叠层粒子模型网络',
        cliHint: '3D Slice Stack / Matrix / Axes',
        onTrigger: () => setTab('graph'),
      },
      {
        id: 'preview',
        key: '7',
        title: 'Preview · 数据样本与可追溯工件预览',
        cliHint: 'm-model data preview',
        onTrigger: () => setTab('data'),
      },
      {
        id: 'locate',
        key: '8',
        title: 'Locate · 算子调用链局部隔离重放',
        cliHint: 'm-model model probe --local',
        onTrigger: () => setTab('probe'),
      },
      {
        id: 'last_diag',
        key: '9',
        title: 'Last Diagnosis · 查看前向故障诊断与轴对比',
        cliHint: 'Failure Provenance & Axis Bar',
        onTrigger: () => setTab('probe'),
      },
      {
        id: 'last_preview',
        key: '0',
        title: 'Last Preview · 查看最近生成的数据预览',
        cliHint: 'Data Preview Artifact',
        onTrigger: () => setTab('data'),
      },
      {
        id: 'welcome_gate',
        key: 'o',
        title: 'Welcome Gate · 唤回 3D 彭罗斯粒子欢迎门户',
        cliHint: 'Penrose Tribar Project Gate',
        onTrigger: () => setWelcomeOpen(true),
      },
      {
        id: 'init',
        key: 'n',
        title: 'Init · 接入并保存现有模型与批次入口',
        cliHint: 'm-model init --model ... --batch ...',
        onTrigger: () => openScaffold('init'),
      },
      {
        id: 'create_cls',
        key: 'b',
        title: 'Create Classification · 创建 tiny-cnn / resnet18 分类工程',
        cliHint: 'm-model create --preset ...',
        onTrigger: () => openScaffold('classification'),
      },
      {
        id: 'create_custom',
        key: 'm',
        title: 'Create Custom Scaffold · 创建多输入自定义模型骨架',
        cliHint: 'm-model scaffold --write-recipe',
        onTrigger: () => openScaffold('custom'),
      },
      {
        id: 'assembly',
        key: 'a',
        title: 'Assembly · 查看与编辑根工厂模块装配接缝',
        cliHint: 'm-model assembly show / set / patch',
        onTrigger: () => setTab('assembly'),
      },
      {
        id: 'layer_edit',
        key: 'w',
        title: 'Variant Layer Edit · 编辑持久变体层参数 (working)',
        cliHint: 'm-model layer set --target variant',
        onTrigger: () => {
          setProbeTargetMode('variant');
          setTab('probe');
        },
      },
      {
        id: 'source_edit',
        key: 'h',
        title: 'Source Edit · 源码事务级 Layer 编辑与撤销',
        cliHint: 'm-model layer set --target source',
        onTrigger: () => {
          setProbeTargetMode('source');
          setTab('probe');
        },
      },
      {
        id: 'data_preview',
        key: 'x',
        title: 'Data & Augment · 数据采样预览与增强流水线',
        cliHint: 'm-model data preview & augment list',
        onTrigger: () => setTab('data'),
      },
      {
        id: 'environment',
        key: 'y',
        title: 'Environment · Python 虚拟环境依赖锁与设备探测',
        cliHint: 'm-model env check / devices / libraries',
        onTrigger: () => setTab('doctor'),
      },
      {
        id: 'components',
        key: 'z',
        title: 'Components · 项目扩展组件发现、登记与校验',
        cliHint: 'm-model component list / discover / add',
        onTrigger: () => setTab('assembly'),
      },
      {
        id: 'supervision',
        key: 't',
        title: 'Supervision Marks · 端口人工语义锚点标记',
        cliHint: 'm-model model mark / marks',
        onTrigger: () => setTab('supervision'),
      },
      {
        id: 'supervision_rules',
        key: 'd',
        title: 'Supervision Rules · finite / range / penalty 监督规则',
        cliHint: 'm-model model supervise rule list / add',
        onTrigger: () => setTab('supervision'),
      },
      {
        id: 'training',
        key: 'r',
        title: 'Training · 启动有限试跑 (Try) 或受监督正式训练',
        cliHint: 'm-model try / train / loop-run',
        onTrigger: () => setTab('train'),
      },
      {
        id: 'runs',
        key: 'j',
        title: 'Runs & Compare · SSE 实时遥测、运行对比与打包导出',
        cliHint: 'm-model runs list / compare / export',
        onTrigger: () => setTab('train'),
      },
      {
        id: 'project_status',
        key: 'c',
        title: 'Project Status · 项目配置版本与变体分支复制',
        cliHint: 'm-model variant list / copy',
        onTrigger: () => setTab('doctor'),
      },
      {
        id: 'settings_cycle',
        key: ',',
        title: 'Style Preset · 切换 CLI 三档动效节奏 (Default/Compact/Story)',
        cliHint: '220ms / 140ms / 320ms',
        onTrigger: () =>
          setWbStyle((s) => (s === 'default' ? 'compact' : s === 'compact' ? 'story' : 'default')),
      },
    ],
    [],
  );

  useEffect(() => {
    const onGlobalKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setPaletteOpen((p) => !p);
        return;
      }
      if (welcomeOpen || paletteOpen || scaffoldOpen || lastReportOpen) return;
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || (e.target as HTMLElement | null)?.isContentEditable) {
        return;
      }
      if (e.ctrlKey || e.metaKey || e.altKey) return;

      if (e.key === '?') {
        e.preventDefault();
        setPaletteOpen(true);
        return;
      }
      const match = commands.find((c) => c.key === e.key.toLowerCase());
      if (match) {
        e.preventDefault();
        soundEngine.playFocusSlice(512);
        match.onTrigger();
      }
    };
    window.addEventListener('keydown', onGlobalKey);
    return () => window.removeEventListener('keydown', onGlobalKey);
  }, [welcomeOpen, paletteOpen, scaffoldOpen, lastReportOpen, commands]);

  const t = COPY[lang];
  const defaultModel = workspace?.project_config?.model || '';
  const defaultBatch = workspace?.project_config?.batch || '';
  const projectState = errorBanner
    ? 'unavailable'
    : workspace?.project_state || (defaultModel ? 'configured' : 'unconfigured');

  return (
    <div className="mm-app">
      {welcomeOpen && (
        <WelcomeGate
          lang={lang}
          theme={theme}
          motionEnabled={motionEnabled}
          projectName={workspace?.project_name || workspace?.project_root?.split(/[\\/]/).pop() || 'model-maven'}
          projectState={projectState}
          soundOn={soundOn}
          onToggleSound={handleToggleSound}
          onEnterWorkbench={() => {
            setSoundOn(soundEngine.isEnabled());
            setWelcomeOpen(false);
          }}
        />
      )}

      <header className="mm-topbar">
        <div className="mm-brand">
          <button
            type="button"
            className="mm-logo-btn mm-mono"
            onClick={() => setWelcomeOpen(true)}
            title="唤回 3D 彭罗斯粒子欢迎页 [Key: o]"
          >
            <span>▲</span>
            <span>m-model</span>
          </button>
          <span style={{ color: 'var(--mm-secondary)' }}>/</span>
          <span className="mm-project-badge mm-mono" title={workspace?.project_root}>
            {workspace?.project_root || 'connecting...'}
          </span>
          {doctor?.data?.torch_available ? (
            <span className="mm-pill mm-pill-ok">PyTorch {doctor.data.torch_version}</span>
          ) : (
            <span className="mm-pill">3D Workbench</span>
          )}
        </div>

        <div className="mm-topbar-actions">
          <button
            type="button"
            className="mm-btn mm-btn-primary"
            onClick={() => openScaffold('init')}
            title="Init / Create / Custom Scaffold [n / b / m]"
          >
            <FolderPlus size={13} /> {t.scaffoldsBtn}
          </button>

          <button
            type="button"
            className="mm-btn"
            onClick={() => setPaletteOpen(true)}
            title="CLI 28-Key Command Palette [Ctrl+K / ?]"
          >
            <Command size={13} /> {t.cmdPaletteBtn} <span className="mm-kbd mm-mono">?</span>
          </button>

          <button
            type="button"
            className="mm-btn"
            onClick={() => setLastReportOpen(true)}
            title="Last CLI Protocol Report [4]"
          >
            <FileJson size={13} /> {t.lastReportBtn}
          </button>

          <select
            className="mm-select mm-mono"
            style={{ width: 150 }}
            value={variant}
            onChange={(e) => setVariant(e.target.value)}
            aria-label="Model Variant"
          >
            <option value="">{t.variantDefault}</option>
            {(workspace?.variants || []).map((v: any) => {
              const name = typeof v === 'string' ? v : v.name;
              return name ? (
                <option key={name} value={name}>
                  variant: {name}
                </option>
              ) : null;
            })}
          </select>

          {/* CLI Appearance Style Preset: Default (220ms) / Compact (140ms) / Story (320ms) */}
          <select
            className="mm-select"
            style={{ width: 124 }}
            value={wbStyle}
            onChange={(e) => setWbStyle(e.target.value as WorkbenchStyle)}
            aria-label="Motion Style Preset"
          >
            <option value="default">{t.styleDefault}</option>
            <option value="compact">{t.styleCompact}</option>
            <option value="story">{t.styleStory}</option>
          </select>

          <button
            type="button"
            className={`mm-btn ${motionEnabled ? '' : 'mm-btn-danger'}`}
            onClick={() => setMotionEnabled((m) => !m)}
            title="Toggle 3D Hop & UI Motion"
          >
            <Sparkles size={13} /> {motionEnabled ? 'Motion' : 'Static'}
          </button>

          <button
            type="button"
            className={`mm-btn ${soundOn ? 'mm-btn-primary' : ''}`}
            onClick={handleToggleSound}
            title="Toggle Tone.js Procedural Sound"
          >
            {soundOn ? <Volume2 size={13} /> : <VolumeX size={13} />}
          </button>

          <button
            type="button"
            className="mm-btn"
            onClick={() => setLang((l) => cycleLang(l))}
            title="Switch Locale (简 / 繁 / EN)"
          >
            <Languages size={13} /> {t.langLabel}
          </button>

          <button
            type="button"
            className="mm-btn"
            onClick={() => setTheme((th) => (th === 'dark' ? 'light' : 'dark'))}
          >
            {theme === 'dark' ? <Sun size={13} /> : <Moon size={13} />}
          </button>

          <button type="button" className="mm-btn" onClick={reloadAll}>
            <RefreshCw size={13} />
          </button>
        </div>
      </header>

      {errorBanner && (
        <div
          style={{
            padding: '6px 16px',
            background: 'var(--mm-error-bg)',
            borderBottom: '1px solid var(--mm-error)',
            color: 'var(--mm-error)',
            fontSize: 12.5,
          }}
        >
          {errorBanner}
        </div>
      )}

      <div className="mm-workspace-body">
        <nav className="mm-sidebar" aria-label="Workbench Sections">
          <div className="mm-nav-list">
            <button
              type="button"
              className={`mm-nav-btn ${tab === 'graph' ? 'active' : ''}`}
              onClick={() => setTab('graph')}
            >
              <span className="mm-nav-btn-left">
                <Boxes size={15} />
                <span>{t.graphStudio}</span>
              </span>
              <span className="mm-kbd mm-mono">6</span>
            </button>

            <button
              type="button"
              className={`mm-nav-btn ${tab === 'probe' ? 'active' : ''}`}
              onClick={() => setTab('probe')}
            >
              <span className="mm-nav-btn-left">
                <Stethoscope size={15} />
                <span>{t.probeRepair}</span>
              </span>
              <span className="mm-kbd mm-mono">2</span>
            </button>

            <button
              type="button"
              className={`mm-nav-btn ${tab === 'assembly' ? 'active' : ''}`}
              onClick={() => setTab('assembly')}
            >
              <span className="mm-nav-btn-left">
                <Puzzle size={15} />
                <span>{t.assemblyComp}</span>
              </span>
              <span className="mm-kbd mm-mono">a</span>
            </button>

            <button
              type="button"
              className={`mm-nav-btn ${tab === 'data' ? 'active' : ''}`}
              onClick={() => setTab('data')}
            >
              <span className="mm-nav-btn-left">
                <Eye size={15} />
                <span>{t.dataAugment}</span>
              </span>
              <span className="mm-kbd mm-mono">x</span>
            </button>

            <button
              type="button"
              className={`mm-nav-btn ${tab === 'supervision' ? 'active' : ''}`}
              onClick={() => setTab('supervision')}
            >
              <span className="mm-nav-btn-left">
                <ShieldCheck size={15} />
                <span>{t.supervision}</span>
              </span>
              <span className="mm-kbd mm-mono">t</span>
            </button>

            <button
              type="button"
              className={`mm-nav-btn ${tab === 'train' ? 'active' : ''}`}
              onClick={() => setTab('train')}
            >
              <span className="mm-nav-btn-left">
                <Activity size={15} />
                <span>{t.trainingRuns}</span>
              </span>
              <span className="mm-kbd mm-mono">r</span>
            </button>

            <button
              type="button"
              className={`mm-nav-btn ${tab === 'doctor' ? 'active' : ''}`}
              onClick={() => setTab('doctor')}
            >
              <span className="mm-nav-btn-left">
                <Cpu size={15} />
                <span>{t.doctorEnv}</span>
              </span>
              <span className="mm-kbd mm-mono">3</span>
            </button>
          </div>

          <div style={{ fontSize: 11, color: 'var(--mm-secondary)', padding: '6px 8px' }}>
            <div style={{ color: 'var(--mm-accent)', fontWeight: 600 }}>Model-Maven 0.2.0</div>
            <div className="mm-mono">CLI 28-Key Parity · 3D WebGL</div>
            <div className="mm-mono" style={{ marginTop: 2 }}>
              Press <span className="mm-kbd">?</span> or <span className="mm-kbd">Ctrl+K</span>
            </div>
          </div>
        </nav>

        <main className="mm-main-pane">
          {tab === 'graph' && (
            <GraphStudio
              lang={lang}
              theme={theme}
              wbStyle={wbStyle}
              motionEnabled={motionEnabled}
              savedGraph={workspace?.model_graph ?? null}
              savedSha256={workspace?.model_graph_sha256 ?? null}
              inspectedModules={inspectedModules}
              onGraphCommitted={reloadAll}
              onJumpToProbe={(layerPath) => {
                if (layerPath) setProbeFocusPath(layerPath);
                setTab('probe');
              }}
            />
          )}

          {tab === 'probe' && (
            <ProbeRepairPanel
              lang={lang}
              defaultModel={defaultModel}
              defaultBatch={defaultBatch}
              variant={variant}
              initialTargetMode={probeTargetMode}
              initialFocusPath={probeFocusPath}
              discoveredFactories={discoveredFactories}
              onInspectedModules={setInspectedModules}
              onRefreshWorkspace={reloadAll}
            />
          )}

          {tab === 'assembly' && (
            <AssemblyComponentsPanel
              defaultModel={defaultModel}
              defaultBatch={defaultBatch}
              variant={variant}
            />
          )}

          {tab === 'data' && <DataAugmentPanel defaultBatch={defaultBatch} />}

          {tab === 'supervision' && (
            <SupervisionPanel
              defaultModel={defaultModel}
              defaultBatch={defaultBatch}
              variant={variant}
            />
          )}

          {tab === 'train' && (
            <TrainingRunsPanel
              lang={lang}
              defaultModel={defaultModel}
              defaultBatch={defaultBatch}
              recentRuns={workspace?.recent_runs ?? []}
              onRefreshRuns={reloadAll}
            />
          )}

          {tab === 'doctor' && (
            <DoctorEnvPanel
              lang={lang}
              workspace={workspace}
              doctor={doctor}
              discoveredFactories={discoveredFactories}
              onRefresh={reloadAll}
            />
          )}
        </main>
      </div>

      <CommandPalette
        open={paletteOpen}
        commands={commands}
        variant={variant}
        onClose={() => setPaletteOpen(false)}
        onReportGenerated={(rep) => {
          setLastReport(rep);
          setLastReportOpen(true);
        }}
      />

      <LastReportDrawer
        report={lastReport}
        open={lastReportOpen}
        onClose={() => setLastReportOpen(false)}
      />

      <ScaffoldInitModal
        open={scaffoldOpen}
        initialTab={scaffoldTab}
        defaultModel={defaultModel}
        defaultBatch={defaultBatch}
        discoveredFactories={discoveredFactories}
        onClose={() => setScaffoldOpen(false)}
        onSuccess={() => {
          setScaffoldOpen(false);
          reloadAll();
        }}
      />
    </div>
  );
};
