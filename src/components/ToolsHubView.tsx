import { useEffect, useMemo, useRef, useState } from 'react'
import clsx from 'clsx'
import { Check, Copy, RefreshCw, Terminal } from 'lucide-react'
import type { IngestState, ScanSessionsResult } from '../types'
import { AgentHubPanel } from './AgentHubPanel'
import { Button } from './ui/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './ui/dialog'
import { Heading } from './ui/heading'

interface ToolsHubViewProps {
  ingestState: IngestState | null
  scanningTarget: string | null
  togglingSourceId: string | null
  mcpBinaryPath: string
  dataDir: string
  onScanSessions: (sources?: string[]) => Promise<ScanSessionsResult | null>
  onToggleIngestSource: (sourceId: string, enabled: boolean) => Promise<void>
  onNotify: (message: string, tone?: 'success' | 'info' | 'error') => void
}

async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text)
      return true
    }
    const el = document.createElement('textarea')
    el.value = text
    el.style.position = 'fixed'
    el.style.opacity = '0'
    document.body.appendChild(el)
    el.select()
    const ok = document.execCommand('copy')
    document.body.removeChild(el)
    return ok
  } catch {
    return false
  }
}

export function ToolsHubView({
  ingestState,
  scanningTarget,
  togglingSourceId,
  mcpBinaryPath,
  dataDir,
  onScanSessions,
  onToggleIngestSource,
  onNotify,
}: ToolsHubViewProps) {
  const [manualModalOpen, setManualModalOpen] = useState(false)
  const [mcpMode, setMcpMode] = useState<'prompt' | 'json'>('prompt')
  const [copiedMcp, setCopiedMcp] = useState(false)
  const copyTimerRef = useRef<number | null>(null)

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current)
      }
    }
  }, [])

  const enabledCount = useMemo(
    () => (ingestState?.sources ?? []).filter((s) => s.enabled).length,
    [ingestState]
  )
  const isScanningAny = scanningTarget !== null
  const isScanningAll = scanningTarget === '__all__'

  const aiSetupPrompt = useMemo(
    () =>
      [
        '请帮我接入本地 Sevo 知识库 MCP 插件，并按以下约定协作：',
        '',
        '1. 插件挂载',
        `- 本机 sevo-mcp 路径：${mcpBinaryPath}（本地数据目录：${dataDir}）`,
        '- 若当前客户端尚未配置 sevo MCP，请先注册为 Stdio MCP 服务（命令即上述路径，无需额外参数）。',
        '',
        '2. 开始任务前读取项目上下文',
        '- 进入仓库开始开发或排查问题前，先调用 sevo_bootstrap（传入当前仓库路径 project_path）读取该项目的置顶重点与笔记索引。',
        '- 遇到具体问题时可调用 sevo_recall 按自然语言问题动态召回相关经验与协作习惯，或使用 sevo_search 关键词检索；命中条目后再调用 sevo_read 阅读全文。',
        '',
        '3. 排障与纠偏留存线索',
        '- 常规顺畅完成的任务无需上报；仅当出现以下情况时，调用 sevo_drop_clue 记录带真实文件路径、函数名或日志字段的客观线索：',
        '  · 被用户纠正了旧认知或错误做法；',
        '  · 排查反直觉问题后找到明确根因并修复；',
        '  · 用户明确要求记录到知识库。',
        '- 一线协作中不要直接改写已有笔记全文；整理线索池时再使用 sevo_list_clues、sevo_prepare_change 与 sevo_submit_change（传 source_clue_ids）生成提案。',
      ].join('\n'),
    [mcpBinaryPath, dataDir]
  )

  const mcpConfigJson = useMemo(
    () =>
      JSON.stringify(
        {
          mcpServers: {
            sevo: {
              command: mcpBinaryPath,
            },
          },
        },
        null,
        2
      ),
    [mcpBinaryPath]
  )

  const handleCopy = async () => {
    const content = mcpMode === 'prompt' ? aiSetupPrompt : mcpConfigJson
    const ok = await copyText(content)
    if (ok) {
      setCopiedMcp(true)
      onNotify(mcpMode === 'prompt' ? '已复制接入 Prompt' : '已复制 MCP JSON', 'success')
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current)
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedMcp(false)
        copyTimerRef.current = null
      }, 2000)
    } else {
      onNotify('复制失败，请手动选中复制', 'error')
    }
  }

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>Harness 接入</Heading>
          <p className="text-[13px] leading-5 text-pretty text-muted-foreground">
            一站式管理本机 Harness 的采集、Hook、记忆接管与 MCP 服务。
          </p>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            onClick={() => {
              setCopiedMcp(false)
              setManualModalOpen(true)
            }}
          >
            <Terminal className="size-3.5" strokeWidth={1.75} />
            <span>手动配置</span>
          </Button>

          <Button
            variant="default"
            size="sm"
            disabled={isScanningAny || enabledCount === 0}
            onClick={() => void onScanSessions()}
          >
            <RefreshCw
              className={clsx('size-3.5', isScanningAll && 'animate-spin')}
              strokeWidth={1.8}
            />
            <span>{isScanningAll ? '正在扫描…' : '扫描已启用源'}</span>
          </Button>
        </div>
      </header>

      <AgentHubPanel
        ingestState={ingestState}
        scanningTarget={scanningTarget}
        togglingSourceId={togglingSourceId}
        onScanSessions={onScanSessions}
        onToggleIngestSource={onToggleIngestSource}
        onNotify={onNotify}
      />

      {/* 手动接入 MCP 弹窗（原独立 MCP 主动接入页收敛至此） */}
      <Dialog open={manualModalOpen} onClose={() => setManualModalOpen(false)} size="xl">
        <DialogTitle>手动接入 Sevo MCP</DialogTitle>
        <DialogDescription>
          对于尚未纳入自动同步的客户端，可直接发给 AI 自动配置，或复制 Stdio JSON 片段手动粘贴。
        </DialogDescription>

        <DialogBody className="space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="inline-flex items-center rounded-lg bg-muted p-0.5">
              <button
                type="button"
                onClick={() => {
                  setMcpMode('prompt')
                  setCopiedMcp(false)
                }}
                className={clsx(
                  'h-7 cursor-pointer rounded-md px-3 text-xs font-medium transition-colors',
                  mcpMode === 'prompt'
                    ? 'bg-card text-foreground shadow-2xs'
                    : 'text-muted-foreground hover:text-foreground'
                )}
              >
                AI 自动接入 Prompt
              </button>
              <button
                type="button"
                onClick={() => {
                  setMcpMode('json')
                  setCopiedMcp(false)
                }}
                className={clsx(
                  'h-7 cursor-pointer rounded-md px-3 text-xs font-medium transition-colors',
                  mcpMode === 'json'
                    ? 'bg-card text-foreground shadow-2xs'
                    : 'text-muted-foreground hover:text-foreground'
                )}
              >
                MCP JSON 配置
              </button>
            </div>

            <Button variant="outline" size="xs" onClick={() => void handleCopy()}>
              {copiedMcp ? (
                <Check className="size-3.5 text-emerald-600" strokeWidth={2} />
              ) : (
                <Copy className="size-3.5" strokeWidth={1.75} />
              )}
              <span>{copiedMcp ? '已复制' : '复制内容'}</span>
            </Button>
          </div>

          <pre className="max-h-80 overflow-auto rounded-xl border border-border bg-muted/40 p-3.5 font-mono text-xs leading-5 whitespace-pre-wrap break-words text-foreground">
            {mcpMode === 'prompt' ? aiSetupPrompt : mcpConfigJson}
          </pre>
        </DialogBody>

        <DialogActions>
          <Button variant="ghost" onClick={() => setManualModalOpen(false)}>
            关闭
          </Button>
        </DialogActions>
      </Dialog>
    </div>
  )
}
