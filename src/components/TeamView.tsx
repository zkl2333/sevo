import { BadgeCheck, RefreshCw } from 'lucide-react'
import type { TeamState } from '../types'
import { Badge } from './catalyst/badge'
import { Button } from './catalyst/button'
import { Heading, Subheading } from './catalyst/heading'
import { Switch } from './catalyst/switch'
import { Code } from './catalyst/text'

interface TeamViewProps {
  teamState: TeamState | null
  busy: boolean
  onToggleHost: (enabled: boolean) => void
  onCheckSync: () => void
  onPublishRelease: () => void
}

function buildContentPreview(content: string): string {
  const lines = content
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith('#') && !line.startsWith('```'))
  if (lines.length === 0) return ''
  return lines.slice(0, 2).join(' ')
}

export function TeamView({
  teamState,
  busy,
  onToggleHost,
  onCheckSync,
  onPublishRelease,
}: TeamViewProps) {
  if (!teamState) return null

  const queuedItems = teamState.inbox.filter((item) => item.status === 'queued')

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <Heading>团队同步</Heading>
          <p className="text-[13px] leading-5 text-pretty text-zinc-500">
            同步团队共享只读副本，个人笔记仅保存在本地。
          </p>
        </div>

        <Button outline disabled={busy} onClick={onCheckSync}>
          <RefreshCw data-slot="icon" strokeWidth={1.75} />
          <span>检查同步</span>
        </Button>
      </header>

      {/* 顶部卡片：团队库同步状态 + 作为团队主节点开关 */}
      <section className="rounded-xl border border-zinc-200/65 bg-white p-5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
        <div className="grid gap-5 lg:grid-cols-12 lg:items-center">
          <div className="space-y-2 lg:col-span-7">
            <div className="flex flex-wrap items-center gap-2">
              <Subheading>团队库同步状态</Subheading>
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

          <div className="rounded-lg bg-zinc-900/[0.028] p-4 lg:col-span-5">
            <div className="flex items-start justify-between gap-4">
              <div className="min-w-0 space-y-1">
                <div className="flex items-center gap-2">
                  <span className="text-[13.5px] font-medium text-zinc-900">作为团队主节点</span>
                  <Badge color={teamState.hostMode ? 'green' : 'zinc'}>
                    {teamState.hostMode ? '已开启' : '未开启'}
                  </Badge>
                </div>
                <p className="text-xs/5 text-pretty text-zinc-500">
                  开启后由本机汇总团队投稿并发布更新；后期可平滑迁至内网服务器
                </p>
                {teamState.hostMode && (
                  <div className="pt-1 text-xs text-zinc-500">
                    本机共享地址：<Code className="font-mono text-[11.5px]">{teamState.hostAddress}</Code>
                  </div>
                )}
              </div>
              <Switch
                checked={teamState.hostMode}
                onChange={onToggleHost}
                color="emerald"
                disabled={busy}
              />
            </div>
          </div>
        </div>
      </section>

      {/* 下方主体：团队投稿收件箱 */}
      <section className="space-y-3.5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <Subheading>团队投稿收件箱</Subheading>
            {teamState.hostMode && (
              <Badge color={queuedItems.length > 0 ? 'amber' : 'zinc'} className="tabular-nums">
                {queuedItems.length} 条待合并
              </Badge>
            )}
          </div>

          {teamState.hostMode && (
            <Button
              color="dark/zinc"
              disabled={busy || queuedItems.length === 0}
              onClick={onPublishRelease}
            >
              <BadgeCheck data-slot="icon" strokeWidth={1.75} />
              <span>合并并发布更新</span>
            </Button>
          )}
        </div>

        {!teamState.hostMode ? (
          <div className="rounded-xl border border-zinc-200/65 bg-white p-5 text-[13px] leading-6 text-pretty text-zinc-600 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
            当前为成员节点，平时会自动下拉已发布的团队共享更新。如需贡献经验，可在「知识库 → 个人」或「待处理」采纳建议后，点击「分享给团队」即可投递。
          </div>
        ) : queuedItems.length === 0 ? (
          <div className="rounded-xl border border-dashed border-zinc-200/90 bg-white/70 px-6 py-8 text-center text-[13px] text-zinc-500">
            收件箱暂无待处理投稿。在「待处理」采纳建议后或「知识库」中点击「分享给团队」即可投递到这里。
          </div>
        ) : (
          <div className="space-y-3">
            {queuedItems.map((item) => {
              const preview = buildContentPreview(item.content)
              return (
                <div
                  key={item.id}
                  className="rounded-xl border border-zinc-200/65 bg-white p-4 shadow-[0_1px_2px_rgba(15,23,42,0.03)]"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <Badge color="amber">待合并</Badge>
                      <Badge color="zinc">{item.project}</Badge>
                      <span className="text-sm font-medium text-zinc-900">{item.title}</span>
                    </div>
                    <span className="text-xs tabular-nums text-zinc-400">
                      {item.author} · {item.createdAt}
                    </span>
                  </div>
                  <p className="mt-2 text-[13px] leading-5 text-pretty text-zinc-600">{item.summary}</p>
                  {preview && (
                    <div className="mt-2.5 rounded-lg bg-zinc-900/[0.028] px-3 py-2 font-mono text-xs/5 text-zinc-600 line-clamp-2">
                      {preview}
                    </div>
                  )}
                </div>
              )
            })}
          </div>
        )}
      </section>
    </div>
  )
}
