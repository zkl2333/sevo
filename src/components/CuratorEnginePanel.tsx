import { useMemo, useState } from 'react'
import clsx from 'clsx'
import {
  Check,
  ChevronDown,
  ChevronRight,
  Loader2,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Star,
  Trash2,
  X,
} from 'lucide-react'
import type {
  CuratorEngineConfigInput,
  CuratorEngineInfo,
  CuratorEngineProtocol,
  CuratorEngineTestResult,
} from '../types'
import { Subheading } from './catalyst/heading'
import { UiSelect } from './ui/select'
import { Switch } from './ui/switch'

interface CuratorEnginePanelProps {
  engines: CuratorEngineInfo[]
  refreshing: boolean
  saving: boolean
  testingEngineId: string | null
  onRefresh: () => Promise<void>
  onSaveEngine: (config: CuratorEngineConfigInput) => Promise<boolean>
  onDeleteEngine: (engineId: string) => Promise<void>
  onSetDefaultEngine: (engineId: string) => Promise<void>
  onTestEngine: (engineId: string) => Promise<CuratorEngineTestResult | null>
}

interface EditorDraft {
  isNew: boolean
  id: string
  label: string
  protocol: CuratorEngineProtocol
  command: string
  argsText: string
  envText: string
  model: string
  enabled: boolean
  note: string
}

function protocolLabel(protocol: CuratorEngineProtocol): string {
  switch (protocol) {
    case 'acp':
      return 'ACP'
    case 'cli_codex':
      return 'Codex CLI'
    case 'cli_claude':
      return 'Claude CLI'
    case 'cli_agy':
      return 'AGY CLI'
    default:
      return protocol
  }
}

function parseArgsText(raw: string): string[] {
  const out: string[] = []
  let current = ''
  let quote: '"' | "'" | null = null
  for (let i = 0; i < raw.length; i += 1) {
    const ch = raw[i]
    if (quote) {
      if (ch === quote) {
        quote = null
      } else {
        current += ch
      }
    } else if (ch === '"' || ch === "'") {
      quote = ch
    } else if (/\s/.test(ch)) {
      if (current) {
        out.push(current)
        current = ''
      }
    } else {
      current += ch
    }
  }
  if (current) out.push(current)
  return out
}

function formatArgsText(args: string[]): string {
  return args.map((a) => (/\s/.test(a) ? `"${a}"` : a)).join(' ')
}

function parseEnvText(raw: string): Record<string, string> {
  const out: Record<string, string> = {}
  for (const line of raw.split('\n')) {
    const trimmed = line.trim()
    if (!trimmed || trimmed.startsWith('#')) continue
    const eq = trimmed.indexOf('=')
    if (eq <= 0) continue
    const key = trimmed.slice(0, eq).trim()
    const val = trimmed.slice(eq + 1).trim()
    if (key) out[key] = val
  }
  return out
}

function formatEnvText(env: Record<string, string>): string {
  return Object.entries(env)
    .map(([k, v]) => `${k}=${v}`)
    .join('\n')
}

export function CuratorEnginePanel({
  engines,
  refreshing,
  saving,
  testingEngineId,
  onRefresh,
  onSaveEngine,
  onDeleteEngine,
  onSetDefaultEngine,
  onTestEngine,
}: CuratorEnginePanelProps) {
  const [draft, setDraft] = useState<EditorDraft | null>(null)
  const [showUnavailable, setShowUnavailable] = useState(false)
  const [testResults, setTestResults] = useState<Record<string, CuratorEngineTestResult>>({})

  const readyEngines = useMemo(
    () => engines.filter((e) => Boolean(e.binaryPath) || !e.builtin || e.customized),
    [engines]
  )
  const missingBuiltinEngines = useMemo(
    () => engines.filter((e) => !e.binaryPath && e.builtin && !e.customized),
    [engines]
  )
  const availableCount = useMemo(() => engines.filter((e) => e.available).length, [engines])

  const openEdit = (engine: CuratorEngineInfo) => {
    setDraft({
      isNew: false,
      id: engine.id,
      label: engine.label,
      protocol: engine.protocol,
      command: engine.command,
      argsText: formatArgsText(engine.args),
      envText: formatEnvText(engine.env),
      model: engine.model || '',
      enabled: engine.enabled,
      note: engine.note,
    })
  }

  const openNewCustom = () => {
    setDraft({
      isNew: true,
      id: `custom-acp-${Date.now().toString(36).slice(-4)}`,
      label: '',
      protocol: 'acp',
      command: '',
      argsText: '--acp',
      envText: '',
      model: '',
      enabled: true,
      note: '自定义 ACP 提炼引擎',
    })
  }

  const handleQuickModelChange = async (engine: CuratorEngineInfo, nextModel: string) => {
    if (nextModel === '__custom__') {
      openEdit(engine)
      return
    }
    if (nextModel === (engine.model || '')) return
    await onSaveEngine({
      id: engine.id,
      label: engine.label,
      protocol: engine.protocol,
      command: engine.command,
      args: engine.args,
      env: engine.env,
      model: nextModel,
      enabled: engine.enabled,
      note: engine.note,
    })
  }

  const handleSaveDraft = async () => {
    if (!draft) return
    const id = draft.id.trim()
    const label = draft.label.trim()
    const command = draft.command.trim()
    if (!id || !label || !command) return

    const ok = await onSaveEngine({
      id,
      label,
      protocol: draft.protocol,
      command,
      args: parseArgsText(draft.argsText),
      env: parseEnvText(draft.envText),
      model: draft.model.trim(),
      enabled: draft.enabled,
      note: draft.note.trim(),
    })
    if (ok) {
      setDraft(null)
    }
  }

  const handleTest = async (engineId: string) => {
    const res = await onTestEngine(engineId)
    if (res) {
      setTestResults((prev) => ({ ...prev, [engineId]: res }))
    }
  }

  const renderEditorCard = (current: EditorDraft) => (
    <div className="rounded-xl border border-zinc-300/75 dark:border-zinc-700/75 bg-zinc-50/75 dark:bg-zinc-800/75 p-4 space-y-3.5">
      <div className="flex items-center justify-between gap-2">
        <span className="text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
          {current.isNew ? '新增自定义 ACP 提炼引擎' : `配置引擎：${current.label || current.id}`}
        </span>
        <button
          type="button"
          onClick={() => setDraft(null)}
          className="inline-flex h-6 items-center justify-center rounded-md px-1.5 text-zinc-400 dark:text-zinc-500 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-700 dark:hover:text-zinc-300"
          aria-label="关闭编辑"
        >
          <X className="size-3.5" strokeWidth={1.8} />
        </button>
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <label className="space-y-1">
          <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">显示名称</span>
          <input
            type="text"
            value={current.label}
            onChange={(e) => setDraft({ ...current, label: e.target.value })}
            placeholder="例如：My Custom ACP"
            className="h-8 w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 text-xs text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
          />
        </label>

        <div className="space-y-1">
          <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">协议模式</span>
          <UiSelect
            ariaLabel="协议模式"
            size="default"
            value={current.protocol}
            onValueChange={(val) =>
              setDraft({ ...current, protocol: val as CuratorEngineProtocol })
            }
            className="w-full"
            options={[
              { value: 'acp', label: '标准 ACP (JSON-RPC stdio)', description: '通用 Agent 协议，自动探测模型' },
              { value: 'cli_codex', label: 'Codex 原生 CLI (codex exec)' },
              { value: 'cli_claude', label: 'Claude 原生 CLI (claude -p)' },
              { value: 'cli_agy', label: 'Antigravity 原生 CLI (agy --print)' },
            ]}
          />
        </div>

        <label className="space-y-1">
          <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
            启动命令（命令名或绝对路径）
          </span>
          <input
            type="text"
            value={current.command}
            onChange={(e) => setDraft({ ...current, command: e.target.value })}
            placeholder="例如：agy / gemini / ~/.local/bin/my-agent"
            className="h-8 w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 font-mono text-xs text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
          />
        </label>

        <label className="space-y-1">
          <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
            启动参数（空格分隔）
          </span>
          <input
            type="text"
            value={current.argsText}
            onChange={(e) => setDraft({ ...current, argsText: e.target.value })}
            placeholder="例如：acp 或 --acp 或 --profile acp"
            className="h-8 w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 font-mono text-xs text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
          />
        </label>

        <label className="space-y-1 sm:col-span-2">
          <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
            指定模型（可选，留空则跟随引擎默认模型）
          </span>
          <input
            type="text"
            list={`model-options-${current.id}`}
            value={current.model}
            onChange={(e) => setDraft({ ...current, model: e.target.value })}
            placeholder="例如：kimi-code/k3、gpt-5、claude-sonnet-4-5 或先点击「测试握手」自动探测"
            className="h-8 w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 font-mono text-xs text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
          />
          {(() => {
            const matched = engines.find((e) => e.id === current.id)
            const opts = matched?.availableModels ?? []
            if (opts.length === 0) return null
            return (
              <datalist id={`model-options-${current.id}`}>
                {opts.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.label}
                  </option>
                ))}
              </datalist>
            )
          })()}
        </label>
      </div>

      <label className="block space-y-1">
        <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
          额外环境变量（可选，每行一条 <code className="font-mono">KEY=VALUE</code>）
        </span>
        <textarea
          rows={2}
          value={current.envText}
          onChange={(e) => setDraft({ ...current, envText: e.target.value })}
          placeholder="例如：ANTHROPIC_BASE_URL=https://..."
          className="w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 py-1.5 font-mono text-[11.5px] leading-5 text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
        />
      </label>

      <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
        <div className="flex items-center gap-2">
          <Switch
            aria-label="启用该提炼引擎"
            color="dark/zinc"
            checked={current.enabled}
            onChange={(enabled) => setDraft({ ...current, enabled })}
          />
          <span className="text-xs text-zinc-600 dark:text-zinc-400">在线索池下拉列表中启用</span>
        </div>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            disabled={saving}
            onClick={() => setDraft(null)}
            className="inline-flex h-7 items-center justify-center rounded-lg px-2.5 text-xs font-medium text-zinc-500 dark:text-zinc-400 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-800 dark:hover:text-zinc-200"
          >
            取消
          </button>
          <button
            type="button"
            disabled={saving || !current.label.trim() || !current.command.trim()}
            onClick={() => void handleSaveDraft()}
            className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
          >
            {saving ? (
              <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.8} />
            ) : (
              <Check className="size-3.5 shrink-0" strokeWidth={2} />
            )}
            <span>保存配置</span>
          </button>
        </div>
      </div>
    </div>
  )

  const renderEngineRow = (engine: CuratorEngineInfo) => {
    const isTesting = testingEngineId === engine.id
    const isEditing = draft && !draft.isNew && draft.id === engine.id
    const testRes = testResults[engine.id]
    const cmdLine = [engine.command, ...engine.args].filter(Boolean).join(' ')

    return (
      <li key={engine.id} className="px-5 py-3.5 transition-colors duration-150 hover:bg-zinc-900/[0.012] dark:bg-white/[0.04]">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span
                className={clsx(
                  'text-[13.5px] leading-snug font-medium',
                  engine.available ? 'text-zinc-900 dark:text-zinc-100' : 'text-zinc-500 dark:text-zinc-400'
                )}
              >
                {engine.label}
              </span>

              <span className="inline-flex items-center justify-center rounded-md bg-zinc-900/[0.05] dark:bg-white/[0.04] px-1.5 py-[3px] font-mono text-[10.5px] leading-none font-medium text-zinc-600 dark:text-zinc-400">
                {protocolLabel(engine.protocol)}
              </span>

              {engine.available ? (
                <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/[0.09] px-1.5 py-[3px] text-[11px] leading-none font-medium text-emerald-700 dark:text-emerald-400">
                  <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" aria-hidden="true" />
                  <span>已就绪</span>
                </span>
              ) : !engine.enabled ? (
                <span className="inline-flex items-center justify-center rounded-md bg-zinc-900/[0.045] dark:bg-white/[0.04] px-1.5 py-[3px] text-[11px] leading-none font-medium text-zinc-500 dark:text-zinc-400">
                  已停用
                </span>
              ) : (
                <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-zinc-900/[0.045] dark:bg-white/[0.04] px-1.5 py-[3px] text-[11px] leading-none font-medium text-zinc-500 dark:text-zinc-400">
                  <span className="size-1.5 shrink-0 rounded-full bg-zinc-300 dark:bg-zinc-700" aria-hidden="true" />
                  <span>未检测到</span>
                </span>
              )}

              {engine.preferred && (
                <span className="inline-flex items-center justify-center gap-1 rounded-md bg-amber-500/[0.11] px-1.5 py-[3px] text-[11px] leading-none font-medium text-amber-800 dark:text-amber-400">
                  <Star className="size-2.5 shrink-0 fill-amber-500/40 text-amber-700 dark:text-amber-400" strokeWidth={2} />
                  <span>默认</span>
                </span>
              )}

              {engine.model && (
                <span
                  title={`当前指定模型：${engine.model}`}
                  className="inline-flex max-w-[200px] items-center truncate rounded-md bg-violet-500/[0.09] px-1.5 py-[3px] font-mono text-[10.5px] leading-none font-medium text-violet-700"
                >
                  {engine.model}
                </span>
              )}

              {engine.customized && (
                <span className="inline-flex items-center justify-center rounded-md bg-sky-500/[0.1] px-1.5 py-[3px] text-[10.5px] leading-none font-medium text-sky-700 dark:text-sky-400">
                  {engine.builtin ? '已自定义' : '自定义'}
                </span>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 font-mono text-[11.5px] leading-4 text-zinc-500 dark:text-zinc-400">
              <span>{cmdLine}</span>
              {engine.binaryPath && (
                <span className="truncate text-zinc-400 dark:text-zinc-500" title={engine.binaryPath}>
                  → {engine.binaryPath}
                </span>
              )}
            </div>

            {engine.binaryPath && (
              <div className="flex flex-wrap items-center gap-2 pt-1">
                <span className="text-[11.5px] font-medium text-zinc-500 dark:text-zinc-400">模型</span>
                {engine.availableModels.length > 0 ? (
                  <UiSelect
                    ariaLabel={`选择 ${engine.label} 模型`}
                    disabled={saving}
                    size="xs"
                    className="max-w-[260px] bg-zinc-50/75 dark:bg-zinc-800/75 font-mono"
                    value={
                      engine.model &&
                      !engine.availableModels.some((m) => m.id === engine.model)
                        ? '__custom__'
                        : engine.model || ''
                    }
                    onValueChange={(val) => void handleQuickModelChange(engine, val)}
                    options={[
                      { value: '', label: '跟随引擎默认' },
                      ...engine.availableModels.map((m) => ({
                        value: m.id,
                        label: m.label !== m.id ? `${m.label}` : m.id,
                        description: m.label !== m.id ? m.id : m.description || undefined,
                      })),
                      ...(engine.model &&
                      !engine.availableModels.some((m) => m.id === engine.model)
                        ? [{ value: '__custom__', label: `${engine.model}（自定义）` }]
                        : []),
                      { value: '__custom__', label: '自定义模型 ID…' },
                    ]}
                  />
                ) : (
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() => openEdit(engine)}
                    className="inline-flex h-6 items-center gap-1 rounded-md border border-dashed border-zinc-200/90 dark:border-zinc-800/90 bg-zinc-50/70 dark:bg-zinc-800/70 px-2 text-[11.5px] text-zinc-500 dark:text-zinc-400 transition-colors hover:border-zinc-300 dark:hover:border-zinc-700 hover:bg-white dark:hover:bg-zinc-900 hover:text-zinc-800 dark:hover:text-zinc-200"
                  >
                    <span className="font-mono">
                      {engine.model ? engine.model : '跟随默认（点「测试握手」探测或点击手填）'}
                    </span>
                  </button>
                )}
              </div>
            )}

            {testRes ? (
              <div
                className={clsx(
                  'text-[11.5px] leading-4',
                  testRes.ok ? 'text-emerald-700 dark:text-emerald-400' : 'text-red-600 dark:text-red-400'
                )}
              >
                {testRes.ok ? '✓ ' : '✕ '}
                {testRes.message}
              </div>
            ) : (
              <p className="text-xs leading-5 text-pretty text-zinc-400 dark:text-zinc-500">{engine.note}</p>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-1">
            {engine.binaryPath && (
              <button
                type="button"
                disabled={isTesting || saving}
                onClick={() => void handleTest(engine.id)}
                className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-40"
              >
                {isTesting ? (
                  <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.75} />
                ) : (
                  <Play className="size-3 shrink-0 text-zinc-400 dark:text-zinc-500" strokeWidth={1.9} />
                )}
                <span>{isTesting ? '测试中…' : engine.protocol === 'acp' ? '测试握手' : '测试连通'}</span>
              </button>
            )}

            {engine.available && !engine.preferred && (
              <button
                type="button"
                disabled={saving}
                onClick={() => void onSetDefaultEngine(engine.id)}
                className="inline-flex h-7 items-center justify-center gap-1 rounded-md px-2 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-40"
              >
                <Star className="size-3 shrink-0" strokeWidth={1.75} />
                <span>设为默认</span>
              </button>
            )}

            <button
              type="button"
              disabled={saving}
              onClick={() => (isEditing ? setDraft(null) : openEdit(engine))}
              className="inline-flex h-7 items-center justify-center gap-1 rounded-md px-2 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-40"
            >
              <Pencil className="size-3 shrink-0" strokeWidth={1.75} />
              <span>配置</span>
            </button>

            {engine.customized && (
              <button
                type="button"
                disabled={saving}
                onClick={() => void onDeleteEngine(engine.id)}
                title={engine.builtin ? '恢复该预设默认配置' : '删除该自定义引擎'}
                className="inline-flex h-7 items-center justify-center gap-1 rounded-md px-2 text-xs leading-none font-medium text-zinc-400 dark:text-zinc-500 transition-[background-color,color] duration-150 hover:bg-red-500/[0.08] hover:text-red-600 dark:hover:text-red-400 disabled:opacity-40"
              >
                {engine.builtin ? (
                  <>
                    <RotateCcw className="size-3 shrink-0" strokeWidth={1.75} />
                    <span>重置</span>
                  </>
                ) : (
                  <>
                    <Trash2 className="size-3 shrink-0" strokeWidth={1.75} />
                    <span>删除</span>
                  </>
                )}
              </button>
            )}
          </div>
        </div>

        {isEditing && draft && <div className="mt-3">{renderEditorCard(draft)}</div>}
      </li>
    )
  }

  return (
    <div className="space-y-4">
      <section className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-zinc-200/55 dark:border-zinc-800/55 px-5 py-3.5">
          <div className="min-w-0 space-y-0.5">
            <div className="flex flex-wrap items-center gap-2">
              <Subheading className="text-[14px]! text-zinc-900 dark:text-zinc-100">
                可配置提炼引擎（ACP / CLI）
              </Subheading>
              <span className="rounded-md bg-zinc-900/[0.05] dark:bg-white/[0.04] px-1.5 py-0.5 text-[11px] leading-none font-medium tabular-nums text-zinc-600 dark:text-zinc-400">
                已就绪 {availableCount} / {engines.length}
              </span>
            </div>
            <p className="text-xs leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
              内置常见 Agent 的标准 ACP（Agent Client Protocol）预设，只读沙盒执行线索提炼；也可自定义任意本地 ACP Server。
            </p>
          </div>

          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              disabled={refreshing}
              onClick={() => void onRefresh()}
              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
            >
              <RefreshCw
                className={clsx('size-3.5 shrink-0', refreshing && 'animate-spin')}
                strokeWidth={1.75}
              />
              <span>重新探测</span>
            </button>

            <button
              type="button"
              onClick={openNewCustom}
              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-2.5 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-colors hover:bg-zinc-700"
            >
              <Plus className="size-3.5 shrink-0" strokeWidth={2} />
              <span>新增 ACP 引擎</span>
            </button>
          </div>
        </div>

        {draft?.isNew && <div className="border-b border-zinc-200/55 dark:border-zinc-800/55 p-4">{renderEditorCard(draft)}</div>}

        {readyEngines.length === 0 ? (
          <div className="px-5 py-8 text-center text-xs leading-5 text-zinc-500 dark:text-zinc-400">
            暂未在本机 PATH 或常见目录检测到已安装的 ACP / CLI 引擎，可展开下方预设指定路径或点击「新增 ACP 引擎」。
          </div>
        ) : (
          <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50">{readyEngines.map(renderEngineRow)}</ul>
        )}
      </section>

      {missingBuiltinEngines.length > 0 && (
        <section className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          <button
            type="button"
            onClick={() => setShowUnavailable((prev) => !prev)}
            className="flex w-full items-center justify-between gap-2 px-5 py-3 text-left transition-colors hover:bg-zinc-900/[0.015] dark:bg-white/[0.04]"
          >
            <div className="flex items-center gap-2">
              {showUnavailable ? (
                <ChevronDown className="size-3.5 text-zinc-400 dark:text-zinc-500" strokeWidth={1.8} />
              ) : (
                <ChevronRight className="size-3.5 text-zinc-400 dark:text-zinc-500" strokeWidth={1.8} />
              )}
              <span className="text-[13px] font-medium text-zinc-700 dark:text-zinc-300">
                其他内置 ACP 预设（本机未检测到）
              </span>
              <span className="rounded-md bg-zinc-900/[0.045] dark:bg-white/[0.04] px-1.5 py-0.5 text-[11px] leading-none tabular-nums text-zinc-500 dark:text-zinc-400">
                {missingBuiltinEngines.length} 项
              </span>
            </div>
            <span className="text-xs text-zinc-400 dark:text-zinc-500">
              {showUnavailable ? '收起' : '展开配置自定义路径'}
            </span>
          </button>

          {showUnavailable && (
            <ul className="divide-y divide-zinc-200/50 dark:divide-zinc-800/50 border-t border-zinc-200/55 dark:border-zinc-800/55">
              {missingBuiltinEngines.map(renderEngineRow)}
            </ul>
          )}
        </section>
      )}
    </div>
  )
}
