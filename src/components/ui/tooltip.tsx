import * as React from 'react'
import { Tooltip as BaseTooltip } from '@base-ui/react/tooltip'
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
