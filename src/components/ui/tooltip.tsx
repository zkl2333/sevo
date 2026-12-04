import * as React from 'react'
import { Tooltip as BaseTooltip } from '@base-ui/react/tooltip'
import { HelpCircle } from 'lucide-react'
import { cn } from '../../lib/utils'

export function TooltipProvider({
  delay = 350,
  ...props
}: React.ComponentPropsWithoutRef<typeof BaseTooltip.Provider>) {
  return <BaseTooltip.Provider delay={delay} {...props} />
}

export interface SimpleTooltipProps {
  content: React.ReactNode
  children: React.ReactElement
  side?: 'top' | 'bottom' | 'left' | 'right'
  className?: string
}

export function SimpleTooltip({
  content,
  children,
  side = 'top',
  className,
}: SimpleTooltipProps) {
  return (
    <BaseTooltip.Root>
      <BaseTooltip.Trigger render={children} />
      <BaseTooltip.Portal>
        <BaseTooltip.Positioner side={side} sideOffset={6} className="z-[80]">
          <BaseTooltip.Popup
            className={cn(
              'max-w-xs rounded-lg bg-primary px-2.5 py-1.5 text-[11.5px] leading-4 font-medium text-primary-foreground shadow-[0_4px_12px_rgba(15,23,42,0.2)] transition-[opacity,transform] duration-120 data-[ending-style]:scale-95 data-[ending-style]:opacity-0 data-[starting-style]:scale-95 data-[starting-style]:opacity-0',
              className
            )}
          >
            {content}
          </BaseTooltip.Popup>
        </BaseTooltip.Positioner>
      </BaseTooltip.Portal>
    </BaseTooltip.Root>
  )
}

export interface HelpTipProps {
  content: React.ReactNode
  side?: 'top' | 'bottom' | 'left' | 'right'
  className?: string
}

export function HelpTip({ content, side = 'top', className }: HelpTipProps) {
  return (
    <SimpleTooltip content={content} side={side}>
      <button
        type="button"
        aria-label="查看说明"
        onClick={(e) => e.stopPropagation()}
        className={cn(
          'inline-flex size-4 shrink-0 cursor-help items-center justify-center rounded-full text-muted-foreground/65 transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring',
          className
        )}
      >
        <HelpCircle className="size-3.5" strokeWidth={1.85} />
      </button>
    </SimpleTooltip>
  )
}
