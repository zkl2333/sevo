import React, { useCallback, useEffect, useRef, useState } from 'react'
import { Dialog as BaseDialog } from '@base-ui/react/dialog'
import { Menu, X } from 'lucide-react'
import { cn } from '../../lib/utils'
import { ScrollArea } from './scroll-area'

export function Sidebar({ className, ...props }: React.ComponentPropsWithoutRef<'nav'>) {
  return <nav {...props} className={cn('flex h-full min-h-0 flex-col', className)} />
}

export function SidebarBody({ className, ...props }: React.ComponentPropsWithoutRef<'div'>) {
  return (
    <div
      {...props}
      className={cn('flex flex-1 flex-col overflow-y-auto p-3.5', className)}
    />
  )
}

export function SidebarFooter({ className, ...props }: React.ComponentPropsWithoutRef<'div'>) {
  return (
    <div
      {...props}
      className={cn(
        'flex flex-col border-t border-sidebar-border px-3.5 py-2.5',
        className
      )}
    />
  )
}

export function SidebarSection({ className, ...props }: React.ComponentPropsWithoutRef<'div'>) {
  return <div {...props} data-slot="section" className={cn('flex flex-col gap-0.5', className)} />
}

export function SidebarLabel({ className, ...props }: React.ComponentPropsWithoutRef<'span'>) {
  return <span {...props} className={cn('truncate', className)} />
}

export interface SidebarItemProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  current?: boolean
}

export function SidebarItem({
  current,
  className,
  children,
  type = 'button',
  ...props
}: SidebarItemProps) {
  return (
    <button
      type={type}
      data-current={current ? 'true' : undefined}
      className={cn(
        'flex w-full cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-[13px] leading-none font-medium text-sidebar-foreground transition-[background-color,color] duration-150',
        '[&>[data-slot=icon]]:size-[16px] [&>[data-slot=icon]]:shrink-0 [&>[data-slot=icon]]:text-muted-foreground/80',
        'hover:bg-sidebar-accent/70 hover:text-sidebar-accent-foreground hover:[&>[data-slot=icon]]:text-sidebar-accent-foreground',
        'data-[current=true]:bg-sidebar-accent data-[current=true]:text-sidebar-accent-foreground data-[current=true]:[&>[data-slot=icon]]:text-sidebar-accent-foreground',
        className
      )}
      {...props}
    >
      {children}
    </button>
  )
}

export function AppShell({
  sidebar,
  mobileTitle = 'Sevo',
  macOverlay = false,
  outerTitleBar = false,
  topChrome,
  children,
}: React.PropsWithChildren<{
  sidebar: React.ReactNode
  mobileTitle?: string
  macOverlay?: boolean
  outerTitleBar?: boolean
  topChrome?: React.ReactNode
}>) {
  const [mobileOpen, setMobileOpen] = useState(false)
  const scrollRef = useRef<HTMLDivElement | null>(null)
  const contentRef = useRef<HTMLDivElement | null>(null)
  const [fadeTop, setFadeTop] = useState(false)
  const [fadeBottom, setFadeBottom] = useState(false)

  const updateScrollFades = useCallback(() => {
    const el = scrollRef.current
    if (!el) return
    setFadeTop(el.scrollTop > 6)
    setFadeBottom(el.scrollHeight - el.clientHeight - el.scrollTop > 6)
  }, [])

  useEffect(() => {
    updateScrollFades()
    const scrollEl = scrollRef.current
    const contentEl = contentRef.current
    if (!scrollEl || typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(updateScrollFades)
    observer.observe(scrollEl)
    if (contentEl) observer.observe(contentEl)
    return () => observer.disconnect()
  }, [updateScrollFades])

  return (
    <div className="relative isolate flex min-h-0 w-full flex-1 overflow-clip bg-surface max-lg:flex-col lg:bg-sidebar">
      {/* Desktop sidebar */}
      <div className="hidden lg:flex lg:h-full lg:w-56 lg:shrink-0 lg:flex-col">{sidebar}</div>

      {/* Mobile drawer (Base UI Dialog) */}
      <BaseDialog.Root open={mobileOpen} onOpenChange={setMobileOpen}>
        <BaseDialog.Portal>
          <BaseDialog.Backdrop className="fixed inset-0 z-50 bg-black/40 backdrop-blur-[1px] transition-opacity duration-150 data-[ending-style]:opacity-0 data-[starting-style]:opacity-0 lg:hidden" />
          <BaseDialog.Viewport className="fixed inset-y-0 left-0 z-50 flex w-72 max-w-[85vw] p-2 lg:hidden">
            <BaseDialog.Popup
              className="flex h-full w-full flex-col rounded-xl border border-border bg-sidebar shadow-xl transition-transform duration-200 ease-out outline-none data-[ending-style]:-translate-x-full data-[starting-style]:-translate-x-full"
            >
              <div className="flex items-center justify-between border-b border-sidebar-border px-3.5 py-2.5">
                <span className="text-xs font-semibold text-foreground">{mobileTitle}</span>
                <BaseDialog.Close
                  aria-label="关闭导航"
                  className="inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
                >
                  <X className="size-4" strokeWidth={1.8} />
                </BaseDialog.Close>
              </div>
              <div className="min-h-0 flex-1" onClick={() => setMobileOpen(false)}>
                {sidebar}
              </div>
            </BaseDialog.Popup>
          </BaseDialog.Viewport>
        </BaseDialog.Portal>
      </BaseDialog.Root>

      {/* Mobile top bar */}
      <header className="flex h-10 shrink-0 items-center gap-2 border-b border-sidebar-border bg-sidebar px-3 lg:hidden">
        <button
          type="button"
          onClick={() => setMobileOpen(true)}
          aria-label="打开导航"
          className="inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
        >
          <Menu className="size-4" strokeWidth={1.8} />
        </button>
        <span className="text-xs font-semibold text-foreground">{mobileTitle}</span>
      </header>

      {/* Main content pane */}
      <main
        className={cn(
          'relative flex min-h-0 flex-1 flex-col lg:min-w-0 lg:pr-2 lg:pb-2',
          outerTitleBar ? 'lg:pt-0' : 'lg:pt-2'
        )}
      >
        {macOverlay && (
          <div
            data-tauri-drag-region
            className="pointer-events-auto absolute inset-x-0 top-0 z-20 hidden h-[38px] lg:block"
          />
        )}
        <div className="main-surface relative flex min-h-0 flex-1 flex-col overflow-hidden bg-surface lg:rounded-xl lg:border lg:border-border lg:shadow-[0_1px_2px_rgba(15,23,42,0.04)]">
          {topChrome}
          {macOverlay && (
            <div data-tauri-drag-region className="hidden h-6 shrink-0 lg:block" />
          )}
          <div className="relative flex min-h-0 flex-1 flex-col">
            <div
              aria-hidden="true"
              className={cn(
                'pointer-events-none absolute inset-x-0 top-0 z-10 h-8 bg-gradient-to-b from-surface via-surface/80 to-transparent transition-opacity duration-200',
                fadeTop ? 'opacity-100' : 'opacity-0'
              )}
            />
            <ScrollArea
              viewportRef={scrollRef}
              onScroll={updateScrollFades}
              viewportClassName={
                topChrome || macOverlay
                  ? 'px-5 pt-1.5 pb-4 lg:px-6 lg:pt-2 lg:pb-5'
                  : 'px-5 py-4 lg:px-6 lg:py-5'
              }
            >
              <div ref={contentRef} className="mx-auto max-w-6xl">
                {children}
              </div>
            </ScrollArea>
            <div
              aria-hidden="true"
              className={cn(
                'pointer-events-none absolute inset-x-0 bottom-0 z-10 h-8 bg-gradient-to-t from-surface via-surface/80 to-transparent transition-opacity duration-200',
                fadeBottom ? 'opacity-100' : 'opacity-0'
              )}
            />
          </div>
        </div>
      </main>
    </div>
  )
}
