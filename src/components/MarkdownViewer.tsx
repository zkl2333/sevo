import { isValidElement, useEffect, useRef, useState, type ReactNode } from 'react'
import { Check, Copy } from 'lucide-react'
import clsx from 'clsx'
import Markdown, { type Components } from 'react-markdown'
import remarkGfm from 'remark-gfm'

export interface MarkdownViewerProps {
  content: string
  className?: string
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

function extractNodeText(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') {
    return String(node)
  }
  if (Array.isArray(node)) {
    return node.map(extractNodeText).join('')
  }
  if (isValidElement<{ children?: ReactNode }>(node)) {
    return extractNodeText(node.props.children)
  }
  return ''
}

function CodeBlock({ language, code }: { language: string; code: string }) {
  const [copied, setCopied] = useState(false)
  const timerRef = useRef<number | null>(null)

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current)
      }
    }
  }, [])

  const handleCopy = async () => {
    const ok = await copyText(code)
    if (!ok) return
    setCopied(true)
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current)
    }
    timerRef.current = window.setTimeout(() => {
      setCopied(false)
      timerRef.current = null
    }, 1800)
  }

  return (
    <div className="my-4 overflow-hidden rounded-xl border border-zinc-200/60 dark:border-zinc-800/60 bg-zinc-50/75 dark:bg-zinc-800/75 shadow-[0_1px_2px_rgba(15,23,42,0.025)]">
      <div className="flex items-center justify-between gap-2 border-b border-zinc-200/55 dark:border-zinc-800/55 bg-zinc-100/55 dark:bg-zinc-800/55 px-3.5 py-1.5">
        <span className="font-mono text-[11px] font-medium tracking-wide text-zinc-500 dark:text-zinc-400">
          {language || 'text'}
        </span>
        <button
          type="button"
          onClick={() => void handleCopy()}
          className={clsx(
            'inline-flex items-center justify-center gap-1 rounded-md px-2 py-1 text-[11px] leading-none font-medium transition-colors duration-150',
            copied
              ? 'bg-emerald-50 dark:bg-emerald-950/50 text-emerald-700 dark:text-emerald-400'
              : 'text-zinc-500 dark:text-zinc-400 hover:bg-zinc-900/[0.045] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100'
          )}
        >
          {copied ? (
            <>
              <Check className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={2} />
              <span>已复制</span>
            </>
          ) : (
            <>
              <Copy className="size-3 shrink-0" strokeWidth={1.75} />
              <span>复制代码</span>
            </>
          )}
        </button>
      </div>
      <pre className="overflow-x-auto px-4 py-3.5 font-mono text-[12.5px]/6 text-zinc-800 dark:text-zinc-200">
        <code>{code}</code>
      </pre>
    </div>
  )
}

const markdownComponents: Components = {
  h1: ({ children }) => (
    <h1 className="mt-6 mb-3.5 border-b border-zinc-200/60 dark:border-zinc-800/60 pb-2 text-[18px]/7 font-semibold tracking-[-0.015em] text-balance text-zinc-900 dark:text-zinc-100 first:mt-0">
      {children}
    </h1>
  ),
  h2: ({ children }) => (
    <h2 className="mt-6 mb-2.5 border-b border-zinc-200/50 dark:border-zinc-800/50 pb-1.5 text-[15px]/6 font-semibold tracking-[-0.01em] text-balance text-zinc-900 dark:text-zinc-100 first:mt-0">
      {children}
    </h2>
  ),
  h3: ({ children }) => (
    <h3 className="mt-4.5 mb-2 text-[14px]/5 font-semibold text-balance text-zinc-900 dark:text-zinc-100 first:mt-0">
      {children}
    </h3>
  ),
  h4: ({ children }) => (
    <h4 className="mt-4 mb-1.5 text-[13px]/5 font-semibold text-zinc-800 dark:text-zinc-200 first:mt-0">{children}</h4>
  ),
  h5: ({ children }) => (
    <h5 className="mt-3.5 mb-1.5 text-xs/5 font-semibold tracking-wide text-zinc-700 dark:text-zinc-300 uppercase first:mt-0">
      {children}
    </h5>
  ),
  h6: ({ children }) => (
    <h6 className="mt-3 mb-1.5 text-xs/5 font-semibold tracking-wide text-zinc-500 dark:text-zinc-400 uppercase first:mt-0">
      {children}
    </h6>
  ),
  p: ({ children }) => (
    <p className="my-2.5 text-[13.5px]/6.5 text-pretty text-zinc-700 dark:text-zinc-300 first:mt-0 last:mb-0">
      {children}
    </p>
  ),
  ul: ({ className, children }) => {
    const isTaskList = Boolean(className?.includes('contains-task-list'))
    return (
      <ul
        className={clsx(
          'my-2.5 space-y-1.5 text-[13.5px]/6.5 text-zinc-700 dark:text-zinc-300',
          isTaskList ? 'list-none pl-0.5' : 'list-disc pl-5 marker:text-zinc-400 dark:marker:text-zinc-500'
        )}
      >
        {children}
      </ul>
    )
  },
  ol: ({ children }) => (
    <ol className="my-2.5 list-decimal space-y-1.5 pl-5 text-[13.5px]/6.5 text-zinc-700 dark:text-zinc-300 marker:font-medium marker:text-zinc-400 dark:marker:text-zinc-500 marker:tabular-nums">
      {children}
    </ol>
  ),
  li: ({ className, children }) => {
    const isTaskItem = Boolean(className?.includes('task-list-item'))
    return (
      <li
        className={clsx(
          'leading-6.5 [&>ol]:my-1.5 [&>ul]:my-1.5',
          isTaskItem ? 'flex items-start gap-2 [&>p]:my-0' : '[&>p]:my-1.5'
        )}
      >
        {children}
      </li>
    )
  },
  input: ({ type, checked, ...rest }) => {
    if (type === 'checkbox') {
      return (
        <input
          type="checkbox"
          checked={Boolean(checked)}
          readOnly
          aria-readonly="true"
          tabIndex={-1}
          className="pointer-events-none mt-1.5 size-3.5 shrink-0 rounded border-zinc-300 dark:border-zinc-700 accent-zinc-800"
        />
      )
    }
    return <input type={type} checked={checked} {...rest} />
  },
  blockquote: ({ children }) => (
    <blockquote className="my-4 rounded-r-lg border-l-[3px] border-zinc-300 dark:border-zinc-700 bg-zinc-50/85 dark:bg-zinc-800/85 px-4 py-2.5 text-[13.5px]/6 text-zinc-600 dark:text-zinc-400 [&>p]:my-1.5 [&>p:first-child]:mt-0 [&>p:last-child]:mb-0">
      {children}
    </blockquote>
  ),
  hr: () => <hr className="my-6 border-0 border-t border-zinc-200/80 dark:border-zinc-800/80" />,
  strong: ({ children }) => <strong className="font-semibold text-zinc-950 dark:text-zinc-50">{children}</strong>,
  em: ({ children }) => <em className="italic text-zinc-800 dark:text-zinc-200">{children}</em>,
  del: ({ children }) => <del className="text-zinc-400 dark:text-zinc-500 line-through">{children}</del>,
  a: ({ href, children }) => {
    const isExternal = Boolean(href && /^https?:\/\//i.test(href))
    return (
      <a
        href={href}
        target={isExternal ? '_blank' : undefined}
        rel={isExternal ? 'noreferrer noopener' : undefined}
        className="font-medium text-zinc-900 dark:text-zinc-100 underline decoration-zinc-300 underline-offset-4 transition-colors hover:text-zinc-950 dark:hover:text-zinc-50 hover:decoration-zinc-600"
      >
        {children}
      </a>
    )
  },
  code: ({ className, children }) => (
    <code
      className={clsx(
        'rounded-md bg-zinc-900/[0.05] dark:bg-white/[0.04] px-1.5 py-0.5 font-mono text-[12.5px] font-medium break-words text-zinc-800 dark:text-zinc-200',
        className
      )}
    >
      {children}
    </code>
  ),
  pre: ({ children }) => {
    if (isValidElement<{ className?: string; children?: ReactNode }>(children)) {
      const codeClass = children.props.className ?? ''
      const langMatch = /language-([^\s]+)/.exec(codeClass)
      const language = langMatch ? langMatch[1] : ''
      const rawCode = extractNodeText(children.props.children).replace(/\n$/, '')
      return <CodeBlock language={language} code={rawCode} />
    }
    return (
      <pre className="my-4 overflow-x-auto rounded-xl border border-zinc-200/85 dark:border-zinc-800/85 bg-zinc-50/90 dark:bg-zinc-800/90 px-4 py-3.5 font-mono text-[12.5px]/6 text-zinc-800 dark:text-zinc-200">
        {children}
      </pre>
    )
  },
  table: ({ children }) => (
    <div className="my-4 overflow-x-auto rounded-xl border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900">
      <table className="min-w-full border-collapse text-left text-[13px]/5">{children}</table>
    </div>
  ),
  thead: ({ children }) => (
    <thead className="bg-zinc-50/95 dark:bg-zinc-800/95 text-xs font-semibold text-zinc-700 dark:text-zinc-300">{children}</thead>
  ),
  tbody: ({ children }) => <tbody className="divide-y divide-zinc-200/70 dark:divide-zinc-800/70 bg-white dark:bg-zinc-900">{children}</tbody>,
  tr: ({ children }) => <tr className="border-b border-zinc-200/70 dark:border-zinc-800/70 last:border-b-0">{children}</tr>,
  th: ({ children }) => (
    <th className="border-b border-zinc-200/85 dark:border-zinc-800/85 px-3.5 py-2 font-semibold whitespace-nowrap text-zinc-800 dark:text-zinc-200">
      {children}
    </th>
  ),
  td: ({ children }) => <td className="px-3.5 py-2 align-top text-zinc-700 dark:text-zinc-300">{children}</td>,
  img: ({ src, alt }) => (
    <img
      src={src}
      alt={alt ?? ''}
      loading="lazy"
      className="my-4 max-w-full rounded-lg bg-zinc-50 dark:bg-zinc-800 outline-1 -outline-offset-1 outline-black/10"
    />
  ),
}

export function MarkdownViewer({ content, className }: MarkdownViewerProps) {
  if (!content.trim()) {
    return (
      <div
        className={clsx(
          'rounded-lg border border-dashed border-zinc-200/90 dark:border-zinc-800/90 bg-zinc-50/60 dark:bg-zinc-800/60 px-4 py-8 text-center text-sm text-zinc-400 dark:text-zinc-500',
          className
        )}
      >
        该笔记暂无正文内容
      </div>
    )
  }

  return (
    <div className={clsx('min-w-0 break-words', className)}>
      <Markdown remarkPlugins={[remarkGfm]} components={markdownComponents}>
        {content}
      </Markdown>
    </div>
  )
}
