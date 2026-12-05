import { useMemo } from 'react'
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  Loader2,
  RefreshCw,
  RotateCw,
  ShieldCheck,
} from 'lucide-react'
import { Button } from './ui/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './ui/dialog'
import { Switch } from './ui/switch'
import type { UpdateStateSnapshot } from '../types'

interface UpdateModalProps {
  open: boolean
  state: UpdateStateSnapshot
  onClose: () => void
  onCheck: () => void
  onDownload: () => void
  onInstall: (stopBusyTasks?: boolean) => void
  onSnooze: () => void
  onUpdatePrefs: (prefs: { autoDownload?: boolean; autoInstall?: boolean }) => void
}

interface ParsedNoteLine {
  kind: 'heading' | 'bullet' | 'text'
  title?: string
  text: string
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
}

function formatTime(epochMs: number | null): string {
  if (!epochMs) return '尚未检查'
  return new Date(epochMs).toLocaleString('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  })
}

function stripInlineMarkdown(raw: string): string {
  return raw
    .replace(/`([^`]+)`/g, '$1')
    .replace(/\*\*([^*]+)\*\*/g, '$1')
    .replace(/\*([^*]+)\*/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
    .trim()
}

/**
 * 清洗 GitHub Release notes，供应用内更新弹窗清爽展示：
 * 1. 去掉与弹窗标题重复的 `### Sevo vX.Y.Z` 顶行；
 * 2. 去掉只适用于 GitHub 网页手动下载的安装包/macOS xattr 引导段；
 * 3. 结构化为紧凑的标题/要点列表，避免长文档 Markdown 样式在弹窗内臃肿变形。
 */
function parseReleaseNotesForModal(raw: string): ParsedNoteLine[] {
  if (!raw.trim()) return []

  const lines = raw.replace(/\r\n/g, '\n').split('\n')
  const out: ParsedNoteLine[] = []
  let inCodeFence = false
  let skipBoilerplate = false

  for (const originalLine of lines) {
    const trimmed = originalLine.trim()
    if (trimmed.startsWith('```')) {
      inCodeFence = !inCodeFence
      continue
    }
    if (inCodeFence) continue
    if (!trimmed || /^-{3,}$/.test(trimmed)) continue

    // 遇到「安装与升级说明 / 手动安装包下载」后半段，直接截断（应用内自动更新无需看手动下载步骤）
    if (
      /^#{1,6}\s+.*(安装与升级|手动安装|下载说明|安装说明)/.test(trimmed) ||
      /macOS\s*首次打开提示/.test(trimmed) ||
      /xattr\s+-cr/.test(trimmed)
    ) {
      skipBoilerplate = true
      continue
    }
    if (skipBoilerplate) {
      // 若后续还有非安装类新大节，允许恢复
      if (/^#{1,4}\s+/.test(trimmed) && !/(安装|下载|macOS)/.test(trimmed)) {
        skipBoilerplate = false
      } else {
        continue
      }
    }

    // 跳过重复的版本号主标题（弹窗顶部已展示）
    if (/^#{1,3}\s+Sevo\s+v?\d+\.\d+/i.test(trimmed)) {
      continue
    }

    // 跳过散落在顶部模板里的网页手动下载指引行
    if (
      /(Windows\s*\(x64\)|macOS\s*\(Apple Silicon\)).*(下载|拖入|安装)/.test(trimmed) ||
      /^>\s*.*(未配置\s*Apple|无法验证开发者|隔离属性|xattr)/.test(trimmed)
    ) {
      continue
    }

    // 二/三/四级小节标题
    const headingMatch = trimmed.match(/^#{2,6}\s+(.+)$/)
    if (headingMatch) {
      const cleanHeading = stripInlineMarkdown(headingMatch[1]).replace(/^[\p{Emoji}\uFE0F\s]+/u, '').trim()
      if (cleanHeading) {
        out.push({ kind: 'heading', text: cleanHeading })
      }
      continue
    }

    // 无序/有序列表项，优先拆出「加粗小标题：说明」结构
    const bulletMatch = trimmed.match(/^(?:[-*+]|(?:\d+\.))\s+(.+)$/)
    if (bulletMatch) {
      const itemRaw = bulletMatch[1].trim()
      const boldSplit = itemRaw.match(/^\*\*([^*]+)\*\*(?:[:：]\s*(.*))?$/)
      if (boldSplit) {
        const title = stripInlineMarkdown(boldSplit[1])
        const rest = stripInlineMarkdown(boldSplit[2] ?? '')
        out.push({
          kind: 'bullet',
          title,
          text: rest,
        })
      } else {
        out.push({
          kind: 'bullet',
          text: stripInlineMarkdown(itemRaw),
        })
      }
      continue
    }

    // 普通引用或说明句
    const plain = stripInlineMarkdown(trimmed.replace(/^>\s*/, ''))
    if (plain) {
      out.push({ kind: 'text', text: plain })
    }
  }

  return out
}

export function UpdateModal({
  open,
  state,
  onClose,
  onCheck,
  onDownload,
  onInstall,
  onSnooze,
  onUpdatePrefs,
}: UpdateModalProps) {
  const { phase } = state
  const isReady = phase === 'ready'
  const isAvailable = phase === 'available'
  const isDownloading = phase === 'downloading'
  const isChecking = phase === 'checking'
  const isInstalling = phase === 'installing'
  const isError = phase === 'error'
  const isCurrent = phase === 'current'

  const parsedNotes = useMemo(() => parseReleaseNotesForModal(state.body), [state.body])

  const percent =
    state.totalBytes && state.totalBytes > 0
      ? Math.min(100, Math.round((state.downloadedBytes / state.totalBytes) * 100))
      : null

  const title = isInstalling
    ? `正在升级至 v${state.version}…`
    : isReady
      ? `v${state.version} 已准备就绪`
      : isDownloading
        ? `正在后台下载 v${state.version}`
        : isAvailable
          ? `发现新版本 v${state.version}`
          : isChecking
            ? '正在检查更新…'
            : isError
              ? '检查或下载更新遇到问题'
              : isCurrent
                ? '当前已是最新版本'
                : '软件更新'

  const subtitle =
    (isReady || isAvailable || isDownloading || isInstalling) && state.version
      ? `v${state.currentVersion} → v${state.version}`
      : `当前版本 v${state.currentVersion} · 上次检查：${formatTime(state.checkedAt)}`

  return (
    <Dialog open={open} onClose={() => !isInstalling && onClose()} size="md">
      <DialogTitle>{title}</DialogTitle>
      <DialogDescription>{subtitle}</DialogDescription>

      <DialogBody className="space-y-3.5">
        {/* 就绪轻提示 */}
        {isReady && (
          <div className="flex items-start gap-2 rounded-lg bg-emerald-500/[0.08] px-3 py-2 text-[12px] leading-relaxed text-emerald-800 dark:bg-emerald-500/12 dark:text-emerald-200">
            <ShieldCheck
              className="mt-0.5 size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"
              strokeWidth={1.9}
            />
            <div className="space-y-0.5">
              <p>更新包已下载并校验完成。点击下方即可立即重启生效，或在退出与闲置时自动升级。</p>
              {state.isDevBuild && (
                <p className="text-[11px] opacity-75">
                  当前为本地开发构建，仅演示状态流转；正式安装包会执行自动替换与重启。
                </p>
              )}
            </div>
          </div>
        )}

        {/* 任务护栏提醒 */}
        {isReady && state.busyBlocked && (
          <div className="flex items-start gap-2 rounded-lg bg-amber-500/[0.09] px-3 py-2 text-[12px] leading-relaxed text-amber-800 dark:bg-amber-500/12 dark:text-amber-200">
            <AlertTriangle
              className="mt-0.5 size-3.5 shrink-0 text-amber-600 dark:text-amber-400"
              strokeWidth={1.9}
            />
            <span>
              后台整理任务正在运行，已暂缓自动重启。你可以等待本轮完成后自动更新，或立即停止后台任务并升级。
            </span>
          </div>
        )}

        {/* 后台下载进度 */}
        {isDownloading && (
          <div className="space-y-2 rounded-lg bg-muted/45 px-3 py-2.5">
            <div className="flex items-center justify-between text-xs text-muted-foreground">
              <span className="inline-flex items-center gap-1.5 text-foreground">
                <Loader2 className="size-3.5 animate-spin text-muted-foreground" strokeWidth={1.8} />
                <span>正在后台静默下载…</span>
              </span>
              <span className="tabular-nums font-mono text-[11px]">
                {percent !== null
                  ? `${percent}% (${formatBytes(state.downloadedBytes)} / ${formatBytes(state.totalBytes ?? 0)})`
                  : formatBytes(state.downloadedBytes)}
              </span>
            </div>
            <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
              <div
                className="h-full rounded-full bg-primary transition-[width] duration-200"
                style={{ width: `${percent ?? 28}%` }}
              />
            </div>
            <p className="text-[11px] text-muted-foreground">
              可随时关闭窗口，下载会在后台继续，不会打断当前操作。
            </p>
          </div>
        )}

        {/* 检查中 */}
        {isChecking && (
          <div className="flex items-center gap-2 py-1 text-[12.5px] text-muted-foreground">
            <Loader2 className="size-3.5 animate-spin" strokeWidth={1.8} />
            <span>正在核对最新版本…</span>
          </div>
        )}

        {/* 已是最新 */}
        {isCurrent && (
          <div className="flex items-center gap-2 rounded-lg bg-muted/40 px-3 py-2 text-[12px] text-muted-foreground">
            <CheckCircle2
              className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"
              strokeWidth={1.9}
            />
            <span>当前已是最新版本，启动时及后台每 45 分钟自动静默检查一次。</span>
          </div>
        )}

        {/* 分类错误与原始详情折叠 */}
        {isError && (
          <div className="space-y-1.5 rounded-lg bg-red-500/[0.08] px-3 py-2.5 text-[12px] text-red-800 dark:bg-red-500/12 dark:text-red-200">
            <p className="leading-relaxed">
              {state.errorMessage || '检查或下载更新失败，请稍后重试。'}
            </p>
            {state.errorDetail && (
              <details className="text-[11px] opacity-85">
                <summary className="cursor-pointer select-none font-medium">查看技术细节</summary>
                <pre className="mt-1.5 max-h-24 overflow-auto rounded-md bg-black/5 p-2 font-mono text-[10.5px] whitespace-pre-wrap break-all dark:bg-white/5">
                  {state.errorDetail}
                </pre>
              </details>
            )}
          </div>
        )}

        {/* 更新内容（仅在过滤掉手动下载模板后仍有实际内容时展示，采用无套娃轻排版） */}
        {(isReady || isAvailable || isDownloading) && parsedNotes.length > 0 && (
          <div className="space-y-1.5 border-t border-border/60 pt-3">
            <div className="text-[11px] font-medium tracking-wide text-muted-foreground">
              更新内容
            </div>
            <div className="max-h-40 space-y-1.5 overflow-y-auto pr-1 text-[12px] leading-[1.55] text-foreground/90">
              {parsedNotes.map((item, idx) => {
                if (item.kind === 'heading') {
                  return (
                    <div
                      key={idx}
                      className="pt-1 text-[11.5px] font-semibold text-foreground first:pt-0"
                    >
                      {item.text}
                    </div>
                  )
                }
                if (item.kind === 'bullet') {
                  return (
                    <div key={idx} className="flex items-start gap-2">
                      <span className="mt-[7px] size-1 shrink-0 rounded-full bg-muted-foreground/60" />
                      <div className="min-w-0 flex-1">
                        {item.title && (
                          <span className="font-medium text-foreground">
                            {item.title}
                            {item.text ? '：' : ''}
                          </span>
                        )}
                        {item.text && <span className="text-muted-foreground">{item.text}</span>}
                      </div>
                    </div>
                  )
                }
                return (
                  <p key={idx} className="text-muted-foreground">
                    {item.text}
                  </p>
                )
              })}
            </div>
          </div>
        )}

        {/* 自动更新偏好（轻分隔，不再厚重套娃框） */}
        <div className="space-y-2.5 border-t border-border/60 pt-3">
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0">
              <div className="text-[12px] font-medium text-foreground">后台自动预下载</div>
              <div className="text-[11px] text-muted-foreground">
                发现新版本后静默准备，点重启时零等待生效
              </div>
            </div>
            <Switch
              checked={state.autoDownload}
              disabled={isInstalling}
              onCheckedChange={(checked) => onUpdatePrefs({ autoDownload: checked })}
            />
          </div>
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0">
              <div className="text-[12px] font-medium text-foreground">
                托盘闲置 / 退出时自动升级
              </div>
              <div className="text-[11px] text-muted-foreground">
                升级前自动备份数据，无后台任务时静默替换
              </div>
            </div>
            <Switch
              checked={state.autoInstall}
              disabled={isInstalling}
              onCheckedChange={(checked) => onUpdatePrefs({ autoInstall: checked })}
            />
          </div>
        </div>
      </DialogBody>

      <DialogActions>
        {isReady || isAvailable ? (
          <Button variant="ghost" disabled={isInstalling} onClick={onSnooze}>
            稍后再说 (24h)
          </Button>
        ) : (
          <Button variant="ghost" disabled={isInstalling} onClick={onClose}>
            {isDownloading || isChecking ? '后台继续' : '关闭'}
          </Button>
        )}

        {isReady && (
          <Button
            variant="default"
            disabled={isInstalling || state.isDevBuild}
            onClick={() => onInstall(state.busyBlocked)}
          >
            {isInstalling ? (
              <RefreshCw className="size-3.5 animate-spin" strokeWidth={1.8} />
            ) : (
              <RotateCw className="size-3.5" strokeWidth={1.8} />
            )}
            <span>
              {isInstalling
                ? '正在升级…'
                : state.busyBlocked
                  ? '停止后台任务并更新'
                  : '立即重启并更新'}
            </span>
          </Button>
        )}

        {isAvailable && (
          <Button variant="default" onClick={onDownload}>
            <Download className="size-3.5" strokeWidth={1.8} />
            <span>后台下载更新</span>
          </Button>
        )}

        {(isError || isCurrent || phase === 'idle') && (
          <Button variant="default" disabled={isChecking} onClick={onCheck}>
            <RefreshCw className={`size-3.5 ${isChecking ? 'animate-spin' : ''}`} strokeWidth={1.8} />
            <span>{isError ? '重新检查' : '立即检查'}</span>
          </Button>
        )}
      </DialogActions>
    </Dialog>
  )
}
