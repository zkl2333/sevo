import { useEffect, useRef, useState } from 'react'
import clsx from 'clsx'
import { BadgeCheck, Check, FolderOpen, Pin, RefreshCw } from 'lucide-react'
import { api } from '../api'
import type { SkillSyncState, TeamState } from '../types'
import { Badge } from './catalyst/badge'
import { Heading, Subheading } from './catalyst/heading'
import { Switch } from './catalyst/switch'
import { Code } from './catalyst/text'

interface DeliveryViewProps {
  skillSyncState: SkillSyncState | null
  skillSyncBusy: boolean
  teamState: TeamState | null
  teamBusy: boolean
  onToggleSkillSync: (enabled: boolean) => void
  onSyncAllSkills: () => void
  onToggleHost: (enabled: boolean) => void
  onCheckTeamSync: () => void
  onPublishRelease: () => void
  onNotify: (message: string, tone?: 'success' | 'info' | 'error') => void
}

function buildContentPreview(content: string): string {
  const lines = content
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith('#') && !line.startsWith('```'))
  if (lines.length === 0) return ''
  return lines.slice(0, 2).join(' ')
}

async function copyPlainText(text: string): Promise<boolean> {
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

export function DeliveryView({
  skillSyncState,
  skillSyncBusy,
  teamState,
  teamBusy,
  onToggleSkillSync,
  onSyncAllSkills,
  onToggleHost,
  onCheckTeamSync,
  onPublishRelease,
  onNotify,
}: DeliveryViewProps) {
  const [copiedSkillsDir, setCopiedSkillsDir] = useState(false)
  const copyTimerRef = useRef<number | null>(null)

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current)
      }
    }
  }, [])

  const skillsEnabled = skillSyncState?.enabled ?? true
  const syncedSkillCount = skillSyncState?.syncedCount ?? 0
  const skillItems = skillSyncState?.items ?? []
  const queuedItems = teamState?.inbox.filter((item) => item.status === 'queued') ?? []

  const handleOpenSkillsDir = async () => {
    const targetDir = skillSyncState?.skillsDir?.trim()
    if (!targetDir) return
    try {
      await api.revealInExplorer(targetDir)
    } catch {
      const ok = await copyPlainText(targetDir)
      if (ok) {
        setCopiedSkillsDir(true)
        if (copyTimerRef.current !== null) {
          window.clearTimeout(copyTimerRef.current)
        }
        copyTimerRef.current = window.setTimeout(() => {
          setCopiedSkillsDir(false)
          copyTimerRef.current = null
        }, 2000)
        onNotify('目录尚未创建或无法直接定位，已复制目录路径', 'info')
      } else {
        onNotify('无法打开 Skills 目录，请检查目录是否已生成', 'error')
      }
    }
  }

  return (
    <div className="space-y-5">
      <header className="space-y-0.5">
        <Heading>分发与同步</Heading>
        <p className="text-[13px] leading-5 text-pretty text-zinc-500">
          将沉淀的项目知识自动生成本机全局 Skills，或同步至团队共享只读副本。
        </p>
      </header>

      {/* 上半区卡片：本机全局 Skills 输出 */}
      <section className="rounded-xl border border-zinc-200/65 bg-white p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="min-w-0 flex-1 space-y-1.5">
            <div className="flex flex-wrap items-center gap-2">
              <Subheading className="text-[14.5px]! text-zinc-900">本机全局 Skills</Subheading>
              {skillsEnabled ? (
                <span className="inline-flex items-center justify-center gap-1.5 rounded-md bg-emerald-500/[0.1] px-2 py-[3.5px] text-[11.5px] leading-none font-medium tabular-nums text-emerald-700">
                  <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" aria-hidden="true" />
                  <span>自动同步中 · {syncedSkillCount} 项</span>
                </span>
              ) : (
                <Badge color="zinc">已暂停</Badge>
              )}
            </div>

            <p className="text-[13px] leading-5 text-pretty text-zinc-500">
              为每个有笔记的项目自动生成标准{' '}
              <code className="font-mono text-[12px] text-zinc-700">SKILL.md</code> 到{' '}
              <code className="font-mono text-[12px] text-zinc-700">~/.agents/skills/</code>
              ，各 AI 编程工具进入对应仓库时可自动识别加载，不污染业务代码仓。
            </p>

            {(skillSyncState?.skillsDir || skillSyncState?.lastSyncedAt) && (
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1 pt-0.5 text-[11.5px] leading-4 text-zinc-400">
                {skillSyncState?.skillsDir && (
                  <span className="truncate font-mono" title={skillSyncState.skillsDir}>
                    输出目录：{skillSyncState.skillsDir}
                  </span>
                )}
                {skillSyncState?.lastSyncedAt && (
                  <span className="shrink-0 tabular-nums">
                    上次同步：{skillSyncState.lastSyncedAt}
                  </span>
                )}
              </div>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              disabled={skillSyncBusy}
              onClick={onSyncAllSkills}
              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 bg-white px-2.5 text-xs leading-none font-medium text-zinc-700 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/85 hover:bg-zinc-50 hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-45"
            >
              <RefreshCw
                className={clsx('size-3.5 shrink-0 text-zinc-500', skillSyncBusy && 'animate-spin')}
                strokeWidth={1.75}
              />
              <span>{skillSyncBusy ? '同步中…' : '立即同步'}</span>
            </button>

            <button
              type="button"
              disabled={!skillSyncState?.skillsDir}
              onClick={() => void handleOpenSkillsDir()}
              className="inline-flex h-7 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs leading-none font-medium text-zinc-600 transition-[background-color,color] duration-150 hover:bg-zinc-900/[0.05] hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-45"
            >
              {copiedSkillsDir ? (
                <>
                  <Check className="size-3.5 shrink-0 text-emerald-600" strokeWidth={2} />
                  <span>已复制路径</span>
                </>
              ) : (
                <>
                  <FolderOpen className="size-3.5 shrink-0 text-zinc-500" strokeWidth={1.75} />
                  <span>打开目录</span>
                </>
              )}
            </button>

            <div className="pl-1">
              <Switch
                aria-label="自动同步本机全局 Skills"
                color="dark/zinc"
                checked={skillsEnabled}
                disabled={skillSyncBusy}
                onChange={onToggleSkillSync}
              />
            </div>
          </div>
        </div>

        {/* 已生成项目 Skills 清单 */}
        <div className="mt-4">
          {skillItems.length === 0 ? (
            <div className="rounded-xl border border-dashed border-zinc-200/90 bg-zinc-50/60 px-4 py-7 text-center text-xs text-zinc-500">
              暂无已生成的本机全局 Skills，新增或导入项目笔记后将自动生成对应目录。
            </div>
          ) : (
            <ul className="divide-y divide-zinc-200/50 rounded-xl bg-zinc-900/[0.025]">
              {skillItems.map((item) => (
                <li
                  key={`${item.project}-${item.skillName}`}
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5"
                >
                  <div className="min-w-0">
                    <div className="truncate text-[13px] leading-5 font-medium text-zinc-800">
                      {item.project}
                    </div>
                    <div
                      className="truncate font-mono text-[11px] leading-4 text-zinc-400"
                      title={item.skillFilePath}
                    >
                      {item.skillName}
                    </div>
                  </div>

                  <div className="flex shrink-0 items-center gap-2.5">
                    {item.pinnedCount > 0 && (
                      <span className="inline-flex items-center justify-center gap-1 rounded-md bg-amber-500/[0.1] px-1.5 py-[3px] text-[11px] leading-none font-medium tabular-nums text-amber-800/90">
                        <Pin
                          className="size-2.5 shrink-0 fill-amber-600/25 text-amber-700/85"
                          strokeWidth={2}
                        />
                        <span>{item.pinnedCount} 置顶</span>
                      </span>
                    )}
                    <span className="text-xs leading-none tabular-nums text-zinc-500">
                      {item.noteCount} 篇笔记
                    </span>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>
      </section>

      {/* 下半区卡片：团队共享同步 */}
      {teamState && (
        <section className="rounded-xl border border-zinc-200/65 bg-white p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
          {/* 顶栏：团队库同步状态 + 检查同步按钮 */}
          <div className="flex flex-wrap items-start justify-between gap-4">
            <div className="min-w-0 flex-1 space-y-1.5">
              <div className="flex flex-wrap items-center gap-2">
                <Subheading className="text-[14.5px]! text-zinc-900">团队共享同步</Subheading>
                <Badge color="sky" className="tabular-nums">
                  已同步 · {teamState.lastSyncedAt}
                </Badge>
                <Badge color="zinc" className="tabular-nums">
                  本机只读副本 {teamState.teamNoteCount} 篇
                </Badge>
              </div>
              <p className="text-[13px] leading-5 text-pretty text-zinc-500">
                个人笔记仅留本机；此处仅同步已发布的团队共享笔记。
              </p>
            </div>

            <button
              type="button"
              disabled={teamBusy}
              onClick={onCheckTeamSync}
              className="inline-flex h-7 shrink-0 items-center justify-center gap-1.5 rounded-lg border border-zinc-200/80 bg-white px-2.5 text-xs leading-none font-medium text-zinc-700 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color] duration-150 hover:border-zinc-300/85 hover:bg-zinc-50 hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-45"
            >
              <RefreshCw
                className={clsx('size-3.5 shrink-0 text-zinc-500', teamBusy && 'animate-spin')}
                strokeWidth={1.75}
              />
              <span>检查同步</span>
            </button>
          </div>

          {/* 作为团队主节点开关面板 */}
          <div className="mt-4 rounded-xl bg-zinc-900/[0.028] px-4 py-3.5">
            <div className="flex items-start justify-between gap-4">
              <div className="min-w-0 space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-[13.5px] leading-snug font-medium text-zinc-900">
                    作为团队主节点
                  </span>
                  <Badge color={teamState.hostMode ? 'green' : 'zinc'}>
                    {teamState.hostMode ? '已开启' : '未开启'}
                  </Badge>
                </div>
                <p className="text-xs/5 text-pretty text-zinc-500">
                  开启后由本机汇总团队投稿并发布更新；后期可平滑迁至内网服务器。
                </p>
                {teamState.hostMode && (
                  <div className="pt-1 text-xs text-zinc-500">
                    本机共享地址：
                    <Code className="font-mono text-[11.5px]">{teamState.hostAddress}</Code>
                  </div>
                )}
              </div>

              <Switch
                aria-label="作为团队主节点"
                checked={teamState.hostMode}
                onChange={onToggleHost}
                color="emerald"
                disabled={teamBusy}
              />
            </div>
          </div>

          {/* 团队投稿收件箱 */}
          <div className="mt-5 space-y-3 border-t border-zinc-200/55 pt-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex items-center gap-2">
                <Subheading className="text-[13.5px]! text-zinc-800">团队投稿收件箱</Subheading>
                {teamState.hostMode && (
                  <Badge
                    color={queuedItems.length > 0 ? 'amber' : 'zinc'}
                    className="tabular-nums"
                  >
                    {queuedItems.length} 条待合并
                  </Badge>
                )}
              </div>

              {teamState.hostMode && (
                <button
                  type="button"
                  disabled={teamBusy || queuedItems.length === 0}
                  onClick={onPublishRelease}
                  className="inline-flex h-8 shrink-0 items-center justify-center gap-1.5 rounded-lg bg-zinc-800 px-3 text-xs leading-none font-medium text-white shadow-[0_1px_2px_rgba(15,23,42,0.08)] transition-[background-color,opacity] duration-150 hover:bg-zinc-700 disabled:cursor-not-allowed disabled:opacity-45"
                >
                  <BadgeCheck className="size-3.5 shrink-0" strokeWidth={1.8} />
                  <span>合并并发布更新</span>
                </button>
              )}
            </div>

            {!teamState.hostMode ? (
              <div className="rounded-xl bg-zinc-900/[0.025] px-4 py-3.5 text-[12.5px] leading-5 text-pretty text-zinc-500">
                当前为成员节点，平时会自动下拉已发布的团队共享更新。如需贡献经验，可在「知识库 → 个人」或「待处理」采纳建议后，点击「分享给团队」投递。
              </div>
            ) : queuedItems.length === 0 ? (
              <div className="rounded-xl border border-dashed border-zinc-200/90 bg-zinc-50/60 px-5 py-7 text-center text-xs text-zinc-500">
                收件箱暂无待处理投稿。在「待处理」采纳建议后或「知识库」中点击「分享给团队」即可投递到这里。
              </div>
            ) : (
              <ul className="divide-y divide-zinc-200/50 rounded-xl bg-zinc-900/[0.025]">
                {queuedItems.map((item) => {
                  const preview = buildContentPreview(item.content)
                  return (
                    <li key={item.id} className="space-y-1.5 px-4 py-3">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <Badge color="amber">待合并</Badge>
                          <Badge color="zinc">{item.project}</Badge>
                          <span className="text-[13.5px] font-medium text-zinc-900">
                            {item.title}
                          </span>
                        </div>
                        <span className="text-xs leading-none tabular-nums text-zinc-400">
                          {item.author} · {item.createdAt}
                        </span>
                      </div>
                      <p className="text-xs leading-5 text-pretty text-zinc-600">{item.summary}</p>
                      {preview && (
                        <div className="rounded-lg bg-white/80 px-3 py-2 font-mono text-[11.5px] leading-5 text-zinc-600 line-clamp-2">
                          {preview}
                        </div>
                      )}
                    </li>
                  )
                })}
              </ul>
            )}
          </div>
        </section>
      )}
    </div>
  )
}
