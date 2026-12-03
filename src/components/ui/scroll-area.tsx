import * as React from 'react'
import { ScrollArea as BaseScrollArea } from '@base-ui/react/scroll-area'
import { cn } from '../../lib/utils'

export interface ScrollAreaProps {
  className?: string
  viewportClassName?: string
  viewportRef?: React.Ref<HTMLDivElement>
  onScroll?: React.UIEventHandler<HTMLDivElement>
  children: React.ReactNode
}

export function ScrollArea({
  className,
  viewportClassName,
  viewportRef,
  onScroll,
  children,
}: ScrollAreaProps) {
  return (
    <BaseScrollArea.Root className={cn('relative flex min-h-0 flex-1 flex-col overflow-hidden', className)}>
      <BaseScrollArea.Viewport
        ref={viewportRef}
        onScroll={onScroll}
        className={cn(
          'scrollbar-none min-h-0 flex-1 overflow-x-hidden overflow-y-auto overscroll-contain outline-none',
          viewportClassName
        )}
      >
        <BaseScrollArea.Content style={{ minWidth: 0 }} className="w-full min-w-0">
          {children}
        </BaseScrollArea.Content>
      </BaseScrollArea.Viewport>

      <BaseScrollArea.Scrollbar
        orientation="vertical"
        className={cn(
          'pointer-events-none absolute top-2 right-1 bottom-2 z-20 flex w-2 justify-center rounded-full p-[1px] opacity-0 transition-opacity duration-200 select-none',
          'data-[hovering]:pointer-events-auto data-[hovering]:opacity-100',
          'data-[scrolling]:pointer-events-auto data-[scrolling]:opacity-100'
        )}
      >
        <BaseScrollArea.Thumb className="w-1.5 rounded-full bg-foreground/20 transition-[background-color,width] duration-150 hover:w-1.5 hover:bg-foreground/38 active:bg-foreground/50" />
      </BaseScrollArea.Scrollbar>
    </BaseScrollArea.Root>
  )
}
