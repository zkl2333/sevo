import { useEffect, useMemo, useRef, useState } from 'react'
import clsx from 'clsx'
import {
  ArrowUp,
  Check,
  ChevronDown,
  ChevronRight,
  Clock,
  Globe,
  Loader2,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Sparkles,
  Terminal,
  Trash2,
  X,
  Zap,
} from 'lucide-react'
import type {
  AutomationSettings,
  CuratorEngineConfigInput,
  CuratorEngineInfo,
  CuratorEngineProtocol,
  CuratorEngineTestResult,
  EngineCooldownInfo,
  ModelSlotTarget,
} from '../types'
import { Subheading } from './ui/heading'
import { UiSelect } from './ui/select'
import { Switch } from './ui/switch'
import { HelpTip } from './ui/tooltip'

interface CuratorEnginePanelProps {
  engines: CuratorEngineInfo[]
  cooldowns?: EngineCooldownInfo[]
  discoveringEngineIds?: Record<string, boolean>
  refreshing: boolean
  saving: boolean
  testingEngineId: string | null
  testingSlot?: 'quality' | 'fast' | null
  automation?: AutomationSettings | null
  savingAutomation?: boolean
  onUpdateAutomation?: (next: AutomationSettings) => void
  onTestModelSlot?: (role: 'quality' | 'fast') => Promise<CuratorEngineTestResult | null>
  onDiscoverModels?: (engineId: string) => Promise<unknown>
  onRefresh: () => Promise<void>
  onSaveEngine: (config: CuratorEngineConfigInput) => Promise<boolean>
  onDeleteEngine: (engineId: string) => Promise<void>
  onSetDefaultEngine: (engineId: string) => Promise<void>
  onTestEngine: (engineId: string) => Promise<CuratorEngineTestResult | null>
  onClearCooldown?: (engineId?: string) => Promise<void>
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
  baseUrl: string
  apiKey: string
  enabled: boolean
  note: string
}

interface ApiPreset {
  id: string
  label: string
  protocol: 'openai_api' | 'anthropic_api'
  baseUrl: string
  defaultModel: string
  note: string
  noKey?: boolean
}

const HTTP_API_PRESETS: ApiPreset[] = [
  {
    id: 'deepseek',
    label: 'DeepSeek',
    protocol: 'openai_api',
    baseUrl: 'https://api.deepseek.com/v1',
    defaultModel: 'deepseek-chat',
    note: '高性价比对话与批量初筛',
  },
  {
    id: 'anthropic',
    label: 'Anthropic',
    protocol: 'anthropic_api',
    baseUrl: 'https://api.anthropic.com',
    defaultModel: 'claude-sonnet-4-5',
    note: 'Claude 原生 Messages API',
  },
  {
    id: 'openai',
    label: 'OpenAI',
    protocol: 'openai_api',
    baseUrl: 'https://api.openai.com/v1',
    defaultModel: 'gpt-4o-mini',
    note: 'OpenAI 官方接口',
  },
  {
    id: 'openrouter',
    label: 'OpenRouter',
    protocol: 'openai_api',
    baseUrl: 'https://openrouter.ai/api/v1',
    defaultModel: 'google/gemini-2.5-flash',
    note: '聚合多厂商模型路由',
  },
  {
    id: 'siliconflow',
    label: '硅基流动',
    protocol: 'openai_api',
    baseUrl: 'https://api.siliconflow.cn/v1',
    defaultModel: 'Qwen/Qwen2.5-7B-Instruct',
    note: '国内高速低价开源模型',
  },
  {
    id: 'bailian',
    label: '阿里云百炼',
    protocol: 'openai_api',
    baseUrl: 'https://dashscope.aliyuncs.com/compatible-mode/v1',
    defaultModel: 'qwen-plus',
    note: '百炼 OpenAI 兼容端点',
  },
  {
    id: 'volcengine',
    label: '火山方舟',
    protocol: 'openai_api',
    baseUrl: 'https://ark.cn-beijing.volces.com/api/v3',
    defaultModel: '',
    note: '填写推理接入点 ID 或模型名',
  },
  {
    id: 'zhipu',
    label: '智谱 GLM',
    protocol: 'openai_api',
    baseUrl: 'https://open.bigmodel.cn/api/paas/v4',
    defaultModel: 'glm-4-flash',
    note: '智谱开放平台 API',
  },
  {
    id: 'moonshot',
    label: 'Kimi API',
    protocol: 'openai_api',
    baseUrl: 'https://api.moonshot.cn/v1',
    defaultModel: 'moonshot-v1-8k',
    note: 'Moonshot 官方接口',
  },
  {
    id: 'ollama',
    label: '本地 Ollama',
    protocol: 'openai_api',
    baseUrl: 'http://127.0.0.1:11434/v1',
    defaultModel: 'qwen2.5:7b',
    note: '免 Key 直连本机模型',
    noKey: true,
  },
]

function isHttpProtocol(protocol: CuratorEngineProtocol): boolean {
  return protocol === 'openai_api' || protocol === 'anthropic_api'
}

function protocolLabel(protocol: CuratorEngineProtocol): string {
  switch (protocol) {
    case 'openai_api':
      return 'OpenAI API'
    case 'anthropic_api':
      return 'Anthropic API'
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

function formatCooldownRemaining(cooldownUntil: number, nowSecs: number): string {
  const diff = Math.max(60, cooldownUntil - nowSecs)
  if (diff >= 3600) {
    return `约 ${Math.ceil(diff / 3600)} 小时后重试`
  }
  return `约 ${Math.max(1, Math.ceil(diff / 60))} 分钟后重试`
}

function findActiveCooldown(
  cooldowns: EngineCooldownInfo[],
  engineId: string,
  model: string | undefined,
  nowSecs: number
): EngineCooldownInfo | null {
  const eid = engineId.trim().toLowerCase()
  if (!eid) return null
  const m = (model || '').trim().toLowerCase()
  let best: EngineCooldownInfo | null = null
  for (const cd of cooldowns) {
    if (cd.cooldownUntil <= nowSecs) continue
    if (cd.engineId.trim().toLowerCase() !== eid) continue
    const cdModel = (cd.model || '').trim().toLowerCase()
    if (cdModel && cdModel !== m) continue
    if (!best || cd.cooldownUntil > best.cooldownUntil) {
      best = cd
    }
  }
  return best
}

export function CuratorEnginePanel({
  engines,
  cooldowns = [],
  discoveringEngineIds = {},
  refreshing,
  saving,
  testingEngineId,
  testingSlot = null,
  automation,
  savingAutomation = false,
  onUpdateAutomation,
  onTestModelSlot,
  onDiscoverModels,
  onRefresh,
  onSaveEngine,
  onDeleteEngine,
  onTestEngine,
  onClearCooldown,
}: CuratorEnginePanelProps) {
  const [draft, setDraft] = useState<EditorDraft | null>(null)
  const [showUnavailable, setShowUnavailable] = useState(false)
  const [testResults, setTestResults] = useState<Record<string, CuratorEngineTestResult>>({})
  const [slotTestResults, setSlotTestResults] = useState<
    Partial<Record<'quality' | 'fast', CuratorEngineTestResult>>
  >({})
  const [modelDrafts, setModelDrafts] = useState<Record<string, string | null>>({})
  const [nowSecs, setNowSecs] = useState(() => Math.floor(Date.now() / 1000))
  const [clearingCooldownId, setClearingCooldownId] = useState<string | null>(null)
  const attemptedDiscoverRef = useRef<Set<string>>(new Set())

  useEffect(() => {
    setNowSecs(Math.floor(Date.now() / 1000))
    if (cooldowns.length === 0) return
    const timer = window.setInterval(() => {
      setNowSecs(Math.floor(Date.now() / 1000))
    }, 30_000)
    return () => window.clearInterval(timer)
  }, [cooldowns])

  const availableEngines = useMemo(() => engines.filter((e) => e.available), [engines])
  const readyEngines = useMemo(
    () => engines.filter((e) => Boolean(e.binaryPath) || !e.builtin || e.customized),
    [engines]
  )
  const missingBuiltinEngines = useMemo(
    () => engines.filter((e) => !e.binaryPath && e.builtin && !e.customized),
    [engines]
  )
  const availableCount = availableEngines.length

  const qualitySlots = automation?.qualitySlots ?? []
  const fastSlots = automation?.fastSlots ?? []

  const effectiveQualityEngine = useMemo(() => {
    const id = qualitySlots[0]?.engineId?.trim() || ''
    if (id) {
      const found = availableEngines.find((e) => e.id === id)
      if (found) return found
    }
    return availableEngines.find((e) => e.preferred) ?? availableEngines[0] ?? null
  }, [qualitySlots, availableEngines])

  const effectiveFastEngine = useMemo(() => {
    const id = fastSlots[0]?.engineId?.trim() || ''
    if (id) {
      const found = availableEngines.find((e) => e.id === id)
      if (found) return found
    }
    return effectiveQualityEngine
  }, [fastSlots, availableEngines, effectiveQualityEngine])

  useEffect(() => {
    if (!onDiscoverModels) return
    for (const engine of engines) {
      if (
        engine.available &&
        engine.availableModels.length === 0 &&
        (engine.protocol === 'acp' ||
          engine.protocol === 'openai_api' ||
          engine.protocol === 'anthropic_api') &&
        !attemptedDiscoverRef.current.has(engine.id)
      ) {
        attemptedDiscoverRef.current.add(engine.id)
        void onDiscoverModels(engine.id)
      }
    }
  }, [engines, effectiveQualityEngine?.id, effectiveFastEngine?.id, onDiscoverModels])

  const updateRoleSlots = (role: 'quality' | 'fast', nextSlots: ModelSlotTarget[]) => {
    if (!automation || !onUpdateAutomation) return
    const trimmed = nextSlots.slice(0, 3)
    if (role === 'quality') {
      onUpdateAutomation({ ...automation, qualitySlots: trimmed })
    } else {
      onUpdateAutomation({ ...automation, fastSlots: trimmed })
    }
  }

  const getBaseSlotsForEdit = (role: 'quality' | 'fast'): ModelSlotTarget[] => {
    const raw = role === 'quality' ? qualitySlots : fastSlots
    if (raw.length > 0) {
      return raw.map((s) => ({ ...s }))
    }
    const baseEngine = role === 'quality' ? effectiveQualityEngine : effectiveFastEngine
    if (!baseEngine) return []
    return [{ engineId: baseEngine.id, model: '', reasoningEffort: '' }]
  }

  const commitSlotModel = (role: 'quality' | 'fast', idx: number, nextModel: string) => {
    const key = `${role}-${idx}`
    setModelDrafts((prev) => ({ ...prev, [key]: null }))
    const base = getBaseSlotsForEdit(role)
    if (!base[idx]) return
    const clean = nextModel.trim()
    if (clean === (base[idx].model || '')) return
    base[idx] = { ...base[idx], model: clean }
    updateRoleSlots(role, base)
  }

  const handleClearCooldownClick = async (engineId: string) => {
    if (!onClearCooldown) return
    setClearingCooldownId(engineId)
    try {
      await onClearCooldown(engineId)
    } finally {
      setClearingCooldownId(null)
    }
  }

  const handleTestSlotClick = async (role: 'quality' | 'fast') => {
    if (!onTestModelSlot) return
    const res = await onTestModelSlot(role)
    if (res) {
      setSlotTestResults((prev) => ({ ...prev, [role]: res }))
    }
  }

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
      baseUrl: engine.baseUrl || '',
      apiKey: engine.apiKey || '',
      enabled: engine.enabled,
      note: engine.note,
    })
  }

  const openNewApi = (preset?: ApiPreset) => {
    const p = preset ?? HTTP_API_PRESETS[0]
    const suffix = Date.now().toString(36).slice(-3)
    const baseId = p.id
    const exists = engines.some((e) => e.id === baseId)
    setDraft({
      isNew: true,
      id: exists ? `${baseId}-${suffix}` : baseId,
      label: p.label,
      protocol: p.protocol,
      command: 'http',
      argsText: '',
      envText: '',
      model: p.defaultModel,
      baseUrl: p.baseUrl,
      apiKey: '',
      enabled: true,
      note: p.note,
    })
  }

  const openNewAcp = () => {
    setDraft({
      isNew: true,
      id: `custom-acp-${Date.now().toString(36).slice(-4)}`,
      label: '',
      protocol: 'acp',
      command: '',
      argsText: '--acp',
      envText: '',
      model: '',
      baseUrl: '',
      apiKey: '',
      enabled: true,
      note: '自定义 ACP 连接',
    })
  }

  const applyPresetToDraft = (preset: ApiPreset) => {
    setDraft((prev) => {
      if (!prev) return prev
      const exists = engines.some((e) => e.id === preset.id)
      return {
        ...prev,
        id: prev.isNew
          ? exists
            ? `${preset.id}-${Date.now().toString(36).slice(-3)}`
            : preset.id
          : prev.id,
        label: preset.label,
        protocol: preset.protocol,
        baseUrl: preset.baseUrl,
        model: preset.defaultModel,
        note: preset.note,
      }
    })
  }

  const handleSaveDraft = async () => {
    if (!draft) return
    const id = draft.id.trim()
    const label = draft.label.trim()
    const isHttp = isHttpProtocol(draft.protocol)
    const command = isHttp ? 'http' : draft.command.trim()
    const baseUrl = draft.baseUrl.trim()
    if (!id || !label) return
    if (isHttp ? !baseUrl : !command) return

    const ok = await onSaveEngine({
      id,
      label,
      protocol: draft.protocol,
      command,
      args: isHttp ? [] : parseArgsText(draft.argsText),
      env: isHttp ? {} : parseEnvText(draft.envText),
      model: draft.model.trim(),
      baseUrl: isHttp ? baseUrl : '',
      apiKey: isHttp ? draft.apiKey.trim() : '',
      enabled: draft.enabled,
      note: draft.note.trim(),
    })
    if (ok) {
      attemptedDiscoverRef.current.delete(id)
      setDraft(null)
    }
  }

  const handleTest = async (engineId: string) => {
    const res = await onTestEngine(engineId)
    if (res) {
      setTestResults((prev) => ({ ...prev, [engineId]: res }))
    }
  }

  const renderSlotRow = (
    role: 'quality' | 'fast',
    idx: number,
    slot: ModelSlotTarget | null,
    isFollowingQuality: boolean
  ) => {
    const isQuality = role === 'quality'
    const isPrimary = idx === 0
    const engineIdVal = isFollowingQuality ? '' : slot?.engineId || ''
    const resolvedEngine = isFollowingQuality
      ? effectiveQualityEngine
      : availableEngines.find((e) => e.id === engineIdVal) ??
        (isPrimary && isQuality ? effectiveQualityEngine : null)
    const modelVal = isFollowingQuality ? '' : slot?.model || ''
    const effortVal = isFollowingQuality ? '' : slot?.reasoningEffort || ''
    const draftKey = `${role}-${idx}`
    const modelDraft = modelDrafts[draftKey] ?? null
    const cachedModels = resolvedEngine?.availableModels ?? []
    const isDiscoveringThis = Boolean(
      resolvedEngine && discoveringEngineIds[resolvedEngine.id] && cachedModels.length === 0
    )
    const isCustomModel = Boolean(modelVal && !cachedModels.some((m) => m.id === modelVal))
    const rowCooldown =
      resolvedEngine && !isFollowingQuality
        ? findActiveCooldown(cooldowns, resolvedEngine.id, modelVal || resolvedEngine.model, nowSecs)
        : null

    const handleEngineChange = (val: string) => {
      if (!isQuality && isPrimary && !val) {
        updateRoleSlots('fast', [])
        return
      }
      const picked = availableEngines.find((e) => e.id === val)
      const base = getBaseSlotsForEdit(role)
      const existingEffort = base[idx]?.reasoningEffort || ''
      base[idx] = {
        engineId: val,
        model: picked?.model || '',
        reasoningEffort: existingEffort,
      }
      updateRoleSlots(role, base)
    }

    const handleModelChange = (val: string) => {
      if (val === '__custom__') {
        setModelDrafts((prev) => ({ ...prev, [draftKey]: modelVal }))
        return
      }
      const base = getBaseSlotsForEdit(role)
      if (!base[idx]) return
      base[idx] = { ...base[idx], model: val }
      updateRoleSlots(role, base)
    }

    const handleEffortChange = (val: string) => {
      const base = getBaseSlotsForEdit(role)
      if (!base[idx]) return
      base[idx] = { ...base[idx], reasoningEffort: val }
      updateRoleSlots(role, base)
    }

    const handleMoveUp = () => {
      const base = getBaseSlotsForEdit(role)
      if (idx <= 0 || idx >= base.length) return
      const tmp = base[idx - 1]
      base[idx - 1] = base[idx]
      base[idx] = tmp
      updateRoleSlots(role, base)
    }

    const handleRemove = () => {
      const base = getBaseSlotsForEdit(role)
      base.splice(idx, 1)
      updateRoleSlots(role, base)
    }

    return (
      <div
        key={draftKey}
        className={clsx(
          'space-y-1.5',
          !isPrimary && 'rounded-lg border border-zinc-200/75 dark:border-zinc-700/70 bg-white/70 dark:bg-zinc-900/55 p-2.5'
        )}
      >
        {!isPrimary && (
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11px] font-medium text-zinc-500 dark:text-zinc-400">
              备用 {idx}
            </span>
            <div className="flex items-center gap-1">
              <button
                type="button"
                disabled={savingAutomation}
                onClick={handleMoveUp}
                title={idx === 1 ? '设为主用' : '上移一位'}
                className="inline-flex h-5 items-center gap-1 rounded px-1.5 text-[10.5px] font-medium text-zinc-500 hover:bg-zinc-200/60 dark:hover:bg-zinc-800 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-40"
              >
                <ArrowUp className="size-3" strokeWidth={2} />
                <span>{idx === 1 ? '设为主用' : '上移'}</span>
              </button>
              <button
                type="button"
                disabled={savingAutomation}
                onClick={handleRemove}
                title="移除此备用模型"
                aria-label="移除备用模型"
                className="inline-flex h-5 w-5 items-center justify-center rounded text-zinc-400 hover:bg-red-50 dark:hover:bg-red-950/50 hover:text-red-600 dark:hover:text-red-400 disabled:opacity-40"
              >
                <X className="size-3" strokeWidth={2} />
              </button>
            </div>
          </div>
        )}

        <div className="grid grid-cols-1 gap-2 sm:grid-cols-12">
          <div className="space-y-1 sm:col-span-4">
            {isPrimary && (
              <span className="block text-[11px] font-medium text-zinc-500 dark:text-zinc-400">
                模型连接
              </span>
            )}
            <UiSelect
              ariaLabel={
                isPrimary
                  ? isQuality
                    ? '选择高质量模型连接'
                    : '选择快模型连接'
                  : `选择备用 ${idx} 模型连接`
              }
              size="xs"
              disabled={savingAutomation || availableEngines.length === 0}
              value={isPrimary && isQuality ? resolvedEngine?.id ?? '' : engineIdVal}
              onValueChange={handleEngineChange}
              className="w-full bg-white dark:bg-zinc-900"
              options={
                !isQuality && isPrimary
                  ? [
                      {
                        value: '',
                        label: effectiveQualityEngine
                          ? `跟随主力模型 · ${effectiveQualityEngine.label}`
                          : '跟随主力模型',
                      },
                      ...availableEngines.map((e) => ({
                        value: e.id,
                        label: e.label,
                        description: protocolLabel(e.protocol),
                      })),
                    ]
                  : availableEngines.length > 0
                    ? availableEngines.map((e) => ({
                        value: e.id,
                        label: e.label,
                        description: protocolLabel(e.protocol),
                      }))
                    : [{ value: '', label: '请先配置模型连接' }]
              }
            />
          </div>

          <div className="space-y-1 sm:col-span-5">
            {isPrimary && (
              <span className="block text-[11px] font-medium text-zinc-500 dark:text-zinc-400">
                指定模型
              </span>
            )}
            {isDiscoveringThis && modelDraft === null ? (
              <div className="flex h-7 w-full items-center gap-1.5 rounded-md border border-zinc-200/85 dark:border-zinc-700/85 bg-white dark:bg-zinc-900 px-2 text-[11.5px] text-zinc-500 dark:text-zinc-400">
                <Loader2 className="size-3 shrink-0 animate-spin" strokeWidth={2} />
                <span className="truncate">正在读取模型列表…</span>
              </div>
            ) : cachedModels.length > 0 && modelDraft === null ? (
              <UiSelect
                ariaLabel={
                  isPrimary
                    ? isQuality
                      ? '选择高质量具体模型'
                      : '选择快模型具体模型'
                    : `选择备用 ${idx} 具体模型`
                }
                size="xs"
                disabled={savingAutomation || !resolvedEngine}
                value={isCustomModel ? '__custom__' : modelVal}
                onValueChange={handleModelChange}
                className="w-full bg-white dark:bg-zinc-900 font-mono"
                options={[
                  {
                    value: '',
                    label: resolvedEngine?.model
                      ? `默认 · ${resolvedEngine.model}`
                      : '跟随连接默认',
                  },
                  ...cachedModels.map((m) => ({
                    value: m.id,
                    label: m.label !== m.id ? m.label : m.id,
                    description: m.label !== m.id ? m.id : undefined,
                  })),
                  ...(isCustomModel
                    ? [{ value: '__custom__', label: `自定义 · ${modelVal}` }]
                    : []),
                  { value: '__custom__', label: '手填模型 ID…' },
                ]}
              />
            ) : (
              <input
                type="text"
                disabled={savingAutomation || !resolvedEngine}
                value={modelDraft !== null ? modelDraft : modelVal}
                onFocus={() => setModelDrafts((prev) => ({ ...prev, [draftKey]: modelVal }))}
                onChange={(e) =>
                  setModelDrafts((prev) => ({ ...prev, [draftKey]: e.target.value }))
                }
                onBlur={(e) => commitSlotModel(role, idx, e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') e.currentTarget.blur()
                  else if (e.key === 'Escape')
                    setModelDrafts((prev) => ({ ...prev, [draftKey]: null }))
                }}
                placeholder={
                  resolvedEngine?.model
                    ? `默认：${resolvedEngine.model}`
                    : isQuality
                      ? '留空跟随默认，或手填模型 ID'
                      : '如 deepseek-chat / flash / qwen2.5'
                }
                className="h-7 w-full rounded-md border border-zinc-200/85 dark:border-zinc-700/85 bg-white dark:bg-zinc-900 px-2 font-mono text-[11.5px] text-zinc-800 dark:text-zinc-200 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none disabled:opacity-45"
              />
            )}
          </div>

          <div className="space-y-1 sm:col-span-3">
            {isPrimary && (
              <span className="block text-[11px] font-medium text-zinc-500 dark:text-zinc-400">
                思考级别
              </span>
            )}
            <UiSelect
              ariaLabel={
                isPrimary
                  ? isQuality
                    ? '选择高质量模型思考级别'
                    : '选择快模型思考级别'
                  : `选择备用 ${idx} 思考级别`
              }
              size="xs"
              disabled={savingAutomation || !resolvedEngine}
              value={effortVal}
              onValueChange={handleEffortChange}
              className="w-full bg-white dark:bg-zinc-900"
              options={[
                { value: '', label: '默认', description: '跟随模型默认' },
                { value: 'off', label: '关闭', description: '不启用深度思考' },
                { value: 'low', label: '低', description: '轻量快速推理' },
                { value: 'medium', label: '中', description: '平衡速度与质量' },
                { value: 'high', label: '高', description: '深度复杂分析' },
              ]}
            />
          </div>
        </div>

        {rowCooldown && resolvedEngine && (
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-amber-500/10 px-2 py-1 text-[11px] text-amber-800 dark:text-amber-300">
            <span className="inline-flex items-center gap-1.5">
              <Clock className="size-3 shrink-0" strokeWidth={2} />
              <span>
                {rowCooldown.reason} · {formatCooldownRemaining(rowCooldown.cooldownUntil, nowSecs)}
              </span>
            </span>
            {onClearCooldown && (
              <button
                type="button"
                disabled={clearingCooldownId === resolvedEngine.id}
                onClick={() => void handleClearCooldownClick(resolvedEngine.id)}
                className="font-medium underline underline-offset-2 hover:opacity-80 disabled:opacity-45"
              >
                立即重试
              </button>
            )}
          </div>
        )}
      </div>
    )
  }

  const handleAddBackup = (role: 'quality' | 'fast') => {
    const base = getBaseSlotsForEdit(role)
    if (base.length >= 3) return
    const usedIds = new Set(base.map((s) => s.engineId.toLowerCase()))
    const nextEngine =
      availableEngines.find((e) => !usedIds.has(e.id.toLowerCase())) ??
      availableEngines[0] ??
      null
    if (!nextEngine) return
    base.push({
      engineId: nextEngine.id,
      model: nextEngine.model || '',
      reasoningEffort: role === 'fast' ? 'low' : '',
    })
    updateRoleSlots(role, base)
  }

  const renderSlotCard = (role: 'quality' | 'fast') => {
    if (!automation || !onUpdateAutomation) return null
    const isQuality = role === 'quality'
    const rawSlots = isQuality ? qualitySlots : fastSlots
    const isFollowingQuality = !isQuality && rawSlots.length === 0
    const primarySlot = rawSlots[0] ?? null
    const backupSlots = rawSlots.slice(1, 3)
    const resolvedEngine = isQuality ? effectiveQualityEngine : effectiveFastEngine
    const isTestingThis = testingSlot === role
    const slotRes = slotTestResults[role]
    const canAddBackup = availableEngines.length > 0 && rawSlots.length < 3

    return (
      <div className="flex flex-col gap-3 rounded-xl border border-zinc-200/75 dark:border-zinc-800/75 bg-zinc-50/70 dark:bg-zinc-800/45 p-3.5">
        <div className="flex items-start justify-between gap-2">
          <div className="space-y-0.5">
            <div className="flex items-center gap-1.5">
              {isQuality ? (
                <Sparkles className="size-3.5 shrink-0 text-amber-500" strokeWidth={1.9} />
              ) : (
                <Zap className="size-3.5 shrink-0 text-emerald-500" strokeWidth={1.95} />
              )}
              <span className="text-[13px] font-semibold text-zinc-900 dark:text-zinc-100">
                {isQuality ? '主力模型' : '快模型'}
              </span>
            </div>
            <p className="text-[11.5px] leading-4 text-zinc-500 dark:text-zinc-400">
              {isQuality
                ? '核实源码、撰写知识提案、体检自愈与项目整理'
                : '批量初筛去噪与线索优先级分级'}
            </p>
          </div>

          {onTestModelSlot && resolvedEngine && (
            <button
              type="button"
              disabled={testingSlot !== null || savingAutomation}
              onClick={() => void handleTestSlotClick(role)}
              className="inline-flex h-6.5 shrink-0 items-center gap-1 rounded-md border border-zinc-200/85 dark:border-zinc-700/85 bg-white dark:bg-zinc-900 px-2 text-[11px] font-medium text-zinc-600 dark:text-zinc-300 transition-colors hover:border-zinc-300 dark:hover:border-zinc-600 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
              title="向该槽位当前选定的模型发送连通校验"
            >
              {isTestingThis ? (
                <Loader2 className="size-3 animate-spin" strokeWidth={2} />
              ) : (
                <Play className="size-2.5" strokeWidth={2.1} />
              )}
              <span>{isTestingThis ? '测试中…' : '实测'}</span>
            </button>
          )}
        </div>

        {renderSlotRow(role, 0, primarySlot, isFollowingQuality)}

        {backupSlots.length > 0 && (
          <div className="space-y-2 border-t border-zinc-200/65 dark:border-zinc-700/65 pt-2.5">
            {backupSlots.map((bSlot, offset) => renderSlotRow(role, offset + 1, bSlot, false))}
          </div>
        )}

        {canAddBackup && (
          <div className="flex items-center justify-between pt-0.5">
            <button
              type="button"
              disabled={savingAutomation}
              onClick={() => handleAddBackup(role)}
              className="inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-[11px] font-medium text-zinc-500 dark:text-zinc-400 transition-colors hover:bg-zinc-200/55 dark:hover:bg-zinc-800 hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
            >
              <Plus className="size-3" strokeWidth={2} />
              <span>添加备用模型</span>
            </button>
            {backupSlots.length > 0 && (
              <span className="text-[10.5px] text-zinc-400 dark:text-zinc-500">
                主用受限时自动顺延切换
              </span>
            )}
          </div>
        )}

        {slotRes && (
          <div
            className={clsx(
              'text-[11px] leading-4',
              slotRes.ok ? 'text-emerald-700 dark:text-emerald-400' : 'text-red-600 dark:text-red-400'
            )}
          >
            {slotRes.ok ? '✓ ' : '✕ '}
            {slotRes.message}
          </div>
        )}
      </div>
    )
  }

  const renderEditorCard = (current: EditorDraft) => {
    const isHttp = isHttpProtocol(current.protocol)
    return (
      <div className="rounded-xl border border-zinc-300/75 dark:border-zinc-700/75 bg-zinc-50/75 dark:bg-zinc-800/75 p-4 space-y-3.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
            {current.isNew
              ? isHttp
                ? '添加 HTTP API / 本地服务连接'
                : '新增本机 ACP / CLI 连接'
              : `配置连接：${current.label || current.id}`}
          </span>
          <button
            type="button"
            onClick={() => setDraft(null)}
            className="inline-flex h-6 items-center justify-center rounded-md px-1.5 text-zinc-400 dark:text-zinc-500 hover:bg-accent hover:text-zinc-700 dark:hover:text-zinc-300"
            aria-label="关闭编辑"
          >
            <X className="size-3.5" strokeWidth={1.8} />
          </button>
        </div>

        {/* 一键常用提供商模板（仅 HTTP API 模式） */}
        {isHttp && current.isNew && (
          <div className="space-y-1.5">
            <span className="block text-[11px] font-medium text-zinc-500 dark:text-zinc-400">
              常用服务商一键填充
            </span>
            <div className="flex flex-wrap gap-1.5">
              {HTTP_API_PRESETS.map((preset) => (
                <button
                  key={preset.id}
                  type="button"
                  onClick={() => applyPresetToDraft(preset)}
                  className={clsx(
                    'inline-flex h-6.5 items-center rounded-md border px-2 text-[11.5px] font-medium transition-colors',
                    current.baseUrl === preset.baseUrl
                      ? 'border-primary bg-primary text-primary-foreground'
                      : 'border-zinc-200/85 dark:border-zinc-700/85 bg-white dark:bg-zinc-900 text-zinc-700 dark:text-zinc-300 hover:border-zinc-300 dark:hover:border-zinc-600'
                  )}
                >
                  {preset.label}
                </button>
              ))}
            </div>
          </div>
        )}

        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <label className="space-y-1">
            <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
              连接名称
            </span>
            <input
              type="text"
              value={current.label}
              onChange={(e) => setDraft({ ...current, label: e.target.value })}
              placeholder={isHttp ? '例如：DeepSeek / 硅基流动 / 本地 Ollama' : '例如：My Custom ACP'}
              className="h-8 w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 text-xs text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
            />
          </label>

          <div className="space-y-1">
            <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
              接口协议
            </span>
            <UiSelect
              ariaLabel="接口协议"
              size="default"
              value={current.protocol}
              onValueChange={(val) =>
                setDraft({ ...current, protocol: val as CuratorEngineProtocol })
              }
              className="w-full"
              options={[
                {
                  value: 'openai_api',
                  label: 'OpenAI 兼容 HTTP API',
                  description: 'DeepSeek / 硅基流动 / OpenRouter / 百炼 / Ollama',
                },
                {
                  value: 'anthropic_api',
                  label: 'Anthropic Messages API',
                  description: 'Claude 官方或兼容中转接口',
                },
                { value: 'acp', label: '标准 ACP · JSON-RPC stdio', description: '本机 Harness 协议' },
                { value: 'cli_codex', label: 'Codex 原生 CLI' },
                { value: 'cli_claude', label: 'Claude 原生 CLI' },
                { value: 'cli_agy', label: 'Antigravity 原生 CLI' },
              ]}
            />
          </div>

          {isHttp ? (
            <>
              <label className="space-y-1 sm:col-span-2">
                <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
                  API Base URL
                </span>
                <input
                  type="text"
                  value={current.baseUrl}
                  onChange={(e) => setDraft({ ...current, baseUrl: e.target.value })}
                  placeholder="例如：https://api.deepseek.com/v1 或 http://127.0.0.1:11434/v1"
                  className="h-8 w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 font-mono text-xs text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
                />
              </label>

              <label className="space-y-1">
                <span className="flex items-center gap-1 text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
                  <span>API Key</span>
                  <HelpTip content="本地 Ollama 等免鉴权服务可留空。" />
                </span>
                <input
                  type="password"
                  value={current.apiKey}
                  onChange={(e) => setDraft({ ...current, apiKey: e.target.value })}
                  placeholder="sk-..."
                  autoComplete="off"
                  className="h-8 w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 font-mono text-xs text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
                />
              </label>

              <label className="space-y-1">
                <span className="flex items-center gap-1 text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
                  <span>默认模型 ID</span>
                  <HelpTip content="选填；留空时保存后会自动发现可用模型列表。" />
                </span>
                <input
                  type="text"
                  value={current.model}
                  onChange={(e) => setDraft({ ...current, model: e.target.value })}
                  placeholder="例如：deepseek-chat / qwen2.5:7b"
                  className="h-8 w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 font-mono text-xs text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
                />
              </label>
            </>
          ) : (
            <>
              <label className="space-y-1">
                <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
                  启动命令
                </span>
                <input
                  type="text"
                  value={current.command}
                  onChange={(e) => setDraft({ ...current, command: e.target.value })}
                  placeholder="命令名或绝对路径，如 agy / gemini"
                  className="h-8 w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 font-mono text-xs text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
                />
              </label>

              <label className="space-y-1">
                <span className="block text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
                  启动参数
                </span>
                <input
                  type="text"
                  value={current.argsText}
                  onChange={(e) => setDraft({ ...current, argsText: e.target.value })}
                  placeholder="空格分隔，如 acp 或 --acp"
                  className="h-8 w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 font-mono text-xs text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
                />
              </label>

              <label className="block space-y-1 sm:col-span-2">
                <span className="flex items-center gap-1 text-[11.5px] font-medium text-zinc-600 dark:text-zinc-400">
                  <span>环境变量</span>
                  <HelpTip content="选填，每行一条 KEY=VALUE。" />
                </span>
                <textarea
                  rows={2}
                  value={current.envText}
                  onChange={(e) => setDraft({ ...current, envText: e.target.value })}
                  placeholder="例如：ANTHROPIC_BASE_URL=https://..."
                  className="w-full rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 py-1.5 font-mono text-[11.5px] leading-5 text-zinc-900 dark:text-zinc-100 focus:border-zinc-400 dark:focus:border-zinc-600 focus:outline-none"
                />
              </label>
            </>
          )}
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
          <div className="flex items-center gap-2">
            <Switch
              aria-label="启用该模型连接"
              color="dark/zinc"
              checked={current.enabled}
              onChange={(enabled) => setDraft({ ...current, enabled })}
            />
            <span className="text-xs text-zinc-600 dark:text-zinc-400">允许在模型槽位中选择</span>
          </div>

          <div className="flex items-center gap-1.5">
            <button
              type="button"
              disabled={saving}
              onClick={() => setDraft(null)}
              className="inline-flex h-7 items-center justify-center rounded-lg px-2.5 text-xs font-medium text-zinc-500 dark:text-zinc-400 hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200"
            >
              取消
            </button>
            <button
              type="button"
              disabled={
                saving ||
                !current.label.trim() ||
                (isHttp ? !current.baseUrl.trim() : !current.command.trim())
              }
              onClick={() => void handleSaveDraft()}
              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg bg-primary px-3 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
            >
              {saving ? (
                <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.8} />
              ) : (
                <Check className="size-3.5 shrink-0" strokeWidth={2} />
              )}
              <span>保存连接</span>
            </button>
          </div>
        </div>
      </div>
    )
  }

  const renderEngineRow = (engine: CuratorEngineInfo) => {
    const isTesting = testingEngineId === engine.id
    const isEditing = draft && !draft.isNew && draft.id === engine.id
    const testRes = testResults[engine.id]
    const isHttp = isHttpProtocol(engine.protocol)
    const isUsedByQuality =
      effectiveQualityEngine?.id === engine.id ||
      qualitySlots.some((s) => s.engineId === engine.id)
    const isUsedByFast =
      effectiveFastEngine?.id === engine.id ||
      fastSlots.some((s) => s.engineId === engine.id)
    const engineCooldown = findActiveCooldown(cooldowns, engine.id, engine.model, nowSecs)
    const endpointSummary = isHttp
      ? engine.baseUrl || engine.binaryPath
      : [engine.command, ...engine.args].filter(Boolean).join(' ')

    return (
      <li key={engine.id} className="px-5 py-3.5 transition-colors duration-150 hover:bg-accent/55">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-1.5">
              {isHttp ? (
                <Globe className="size-3.5 shrink-0 text-sky-600/85 dark:text-sky-400/85" strokeWidth={1.8} />
              ) : (
                <Terminal className="size-3.5 shrink-0 text-zinc-400 dark:text-zinc-500" strokeWidth={1.8} />
              )}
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

              {isUsedByQuality && (
                <span className="inline-flex items-center gap-1 rounded-md bg-amber-500/[0.11] px-1.5 py-[3px] text-[10.5px] leading-none font-medium text-amber-800 dark:text-amber-400">
                  <Sparkles className="size-2.5 shrink-0" strokeWidth={2} />
                  <span>高质量</span>
                </span>
              )}

              {isUsedByFast && (
                <span className="inline-flex items-center gap-1 rounded-md bg-emerald-500/[0.11] px-1.5 py-[3px] text-[10.5px] leading-none font-medium text-emerald-700 dark:text-emerald-400">
                  <Zap className="size-2.5 shrink-0" strokeWidth={2} />
                  <span>快模型</span>
                </span>
              )}

              {engine.availableModels.length > 0 && (
                <span className="rounded-md bg-violet-500/[0.08] px-1.5 py-[3px] text-[10.5px] leading-none tabular-nums text-violet-700 dark:text-violet-300">
                  {engine.availableModels.length} 个模型
                </span>
              )}

              {engineCooldown && (
                <span className="inline-flex items-center gap-1 rounded-md bg-amber-500/12 px-1.5 py-[3px] text-[10.5px] leading-none font-medium text-amber-800 dark:text-amber-300">
                  <Clock className="size-2.5 shrink-0" strokeWidth={2} />
                  <span>
                    {engineCooldown.reason} · {formatCooldownRemaining(engineCooldown.cooldownUntil, nowSecs)}
                  </span>
                </span>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 font-mono text-[11.5px] leading-4 text-zinc-500 dark:text-zinc-400">
              <span className="truncate">{endpointSummary}</span>
              {!isHttp && engine.binaryPath && (
                <span className="truncate text-zinc-400 dark:text-zinc-500" title={engine.binaryPath}>
                  → {engine.binaryPath}
                </span>
              )}
            </div>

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
            {engineCooldown && onClearCooldown && (
              <button
                type="button"
                disabled={clearingCooldownId === engine.id || saving}
                onClick={() => void handleClearCooldownClick(engine.id)}
                className="inline-flex h-7 items-center justify-center rounded-md px-2 text-xs leading-none font-medium text-amber-700 dark:text-amber-300 transition-[background-color,color] duration-150 hover:bg-amber-500/12 disabled:opacity-40"
              >
                立即重试
              </button>
            )}

            {(isHttp ? Boolean(engine.baseUrl) : Boolean(engine.binaryPath)) && (
              <button
                type="button"
                disabled={isTesting || saving}
                onClick={() => void handleTest(engine.id)}
                className="inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-40"
              >
                {isTesting ? (
                  <Loader2 className="size-3.5 shrink-0 animate-spin" strokeWidth={1.75} />
                ) : (
                  <Play className="size-3 shrink-0 text-zinc-400 dark:text-zinc-500" strokeWidth={1.9} />
                )}
                <span>
                  {isTesting
                    ? '探测中…'
                    : isHttp || engine.protocol === 'acp'
                      ? '测试并拉取模型'
                      : '测试连通'}
                </span>
              </button>
            )}

            <button
              type="button"
              disabled={saving}
              onClick={() => (isEditing ? setDraft(null) : openEdit(engine))}
              className="inline-flex h-7 items-center justify-center gap-1 rounded-md px-2 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-40"
            >
              <Pencil className="size-3 shrink-0" strokeWidth={1.75} />
              <span>配置</span>
            </button>

            {engine.customized && (
              <button
                type="button"
                disabled={saving}
                onClick={() => void onDeleteEngine(engine.id)}
                className="inline-flex h-7 items-center justify-center gap-1 rounded-md px-2 text-xs leading-none font-medium text-zinc-400 dark:text-zinc-500 transition-[background-color,color] duration-150 hover:bg-red-50 dark:hover:bg-red-950/50 hover:text-red-600 dark:hover:text-red-400 disabled:opacity-40"
                title={engine.builtin ? '恢复内置默认配置' : '删除此自定义连接'}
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
      {/* 上层：对称双模型槽位 */}
      {automation && onUpdateAutomation && (
        <section className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 p-4 shadow-[0_1px_2px_rgba(15,23,42,0.03)] space-y-3">
          <div className="flex items-center gap-2">
            <Subheading className="text-[14px]! text-zinc-900 dark:text-zinc-100">
              双模型槽位
            </Subheading>
            <HelpTip content="两个槽位均可自由选用下方任意本机 CLI / ACP、OpenAI 或 Anthropic 兼容 API 与 Ollama 连接。" />
          </div>

          <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
            {renderSlotCard('quality')}
            {renderSlotCard('fast')}
          </div>
        </section>
      )}

      {/* 下层：统一模型连接管理 */}
      <section className="rounded-xl border border-zinc-200/65 dark:border-zinc-800/65 bg-white dark:bg-zinc-900 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-zinc-200/55 dark:border-zinc-800/55 px-5 py-3.5">
          <div className="min-w-0 space-y-0.5">
            <div className="flex flex-wrap items-center gap-2">
              <Subheading className="text-[14px]! text-zinc-900 dark:text-zinc-100">
                模型连接
              </Subheading>
              <span className="rounded-md bg-zinc-900/[0.05] dark:bg-white/[0.04] px-1.5 py-0.5 text-[11px] leading-none font-medium tabular-nums text-zinc-600 dark:text-zinc-400">
                已就绪 {availableCount} / {engines.length}
              </span>
            </div>
            <p className="text-xs leading-5 text-pretty text-zinc-500 dark:text-zinc-400">
              管理本机已登录 CLI/ACP 与直连 HTTP API / Ollama；保存或连接后自动拉取可用模型，无需先点测试。
            </p>
          </div>

          <div className="flex flex-wrap shrink-0 items-center gap-1.5">
            <button
              type="button"
              disabled={refreshing}
              onClick={() => void onRefresh()}
              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-600 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-accent hover:text-zinc-900 dark:hover:text-zinc-100 disabled:opacity-45"
            >
              <RefreshCw
                className={clsx('size-3.5 shrink-0', refreshing && 'animate-spin')}
                strokeWidth={1.75}
              />
              <span>重新探测</span>
            </button>

            <button
              type="button"
              onClick={openNewAcp}
              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/85 dark:border-zinc-700/85 bg-white dark:bg-zinc-900 px-2.5 text-xs leading-none font-medium text-zinc-700 dark:text-zinc-300 transition-colors hover:bg-accent"
            >
              <Plus className="size-3.5 shrink-0" strokeWidth={2} />
              <span>自定义 ACP</span>
            </button>

            <button
              type="button"
              onClick={() => openNewApi()}
              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg bg-primary px-2.5 text-xs leading-none font-medium text-primary-foreground shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-colors hover:opacity-90"
            >
              <Globe className="size-3.5 shrink-0" strokeWidth={1.9} />
              <span>添加 API / Ollama</span>
            </button>
          </div>
        </div>

        {draft?.isNew && (
          <div className="border-b border-zinc-200/55 dark:border-zinc-800/55 p-4">
            {renderEditorCard(draft)}
          </div>
        )}

        {readyEngines.length === 0 ? (
          <div className="px-5 py-8 text-center text-xs text-zinc-500 dark:text-zinc-400">
            本机暂未检测到已安装的 CLI 工具；可直接点击右上角「添加 API / Ollama」接入 DeepSeek、硅基流动、Anthropic 或本地 Ollama。
          </div>
        ) : (
          <ul className="divide-y divide-zinc-200/55 dark:divide-zinc-800/55">
            {readyEngines.map((engine) => renderEngineRow(engine))}
          </ul>
        )}

        {missingBuiltinEngines.length > 0 && (
          <div className="border-t border-zinc-200/55 dark:border-zinc-800/55">
            <button
              type="button"
              onClick={() => setShowUnavailable((prev) => !prev)}
              className="flex w-full items-center justify-between gap-2 px-5 py-2.5 text-left text-xs font-medium text-zinc-500 dark:text-zinc-400 transition-colors hover:bg-accent hover:text-zinc-800 dark:hover:text-zinc-200"
            >
              <span className="inline-flex items-center gap-1.5">
                {showUnavailable ? (
                  <ChevronDown className="size-3.5 shrink-0" strokeWidth={1.8} />
                ) : (
                  <ChevronRight className="size-3.5 shrink-0" strokeWidth={1.8} />
                )}
                <span>其他内置 CLI</span>
                <span className="rounded bg-muted px-1.5 py-0.5 text-[10.5px] leading-none tabular-nums text-muted-foreground">
                  {missingBuiltinEngines.length}
                </span>
              </span>
              <span className="text-[11px] font-normal text-zinc-400 dark:text-zinc-500">
                可手动指定路径启用
              </span>
            </button>

            {showUnavailable && (
              <ul className="divide-y divide-zinc-200/55 dark:divide-zinc-800/55 border-t border-zinc-200/55 dark:border-zinc-800/55">
                {missingBuiltinEngines.map((engine) => renderEngineRow(engine))}
              </ul>
            )}
          </div>
        )}
      </section>
    </div>
  )
}
