import * as React from 'react'
import { Dialog as BaseDialog } from '@base-ui/react/dialog'
import { cn } from '../../lib/utils'

const sizeMap = {
  sm: 'sm:max-w-sm',
  md: 'sm:max-w-md',
  lg: 'sm:max-w-lg',
  xl: 'sm:max-w-xl',
  '2xl': 'sm:max-w-2xl',
  '3xl': 'sm:max-w-3xl',
} as const

export interface DialogProps {
  open: boolean
  onClose: (open: boolean) => void
  size?: keyof typeof sizeMap
  className?: string
  children: React.ReactNode
}

export function Dialog({ open, onClose, size = 'lg', className, children }: DialogProps) {
  return (
    <BaseDialog.Root open={open} onOpenChange={(next) => { if (!next) onClose(false) }}>
      <BaseDialog.Portal>
        <BaseDialog.Backdrop className="fixed inset-0 z-50 bg-black/30 backdrop-blur-[2px] transition-opacity duration-150 data-[ending-style]:opacity-0 data-[starting-style]:opacity-0 dark:bg-black/60" />
        <BaseDialog.Viewport className="fixed inset-0 z-50 flex items-center justify-center p-4 sm:p-6">
          <BaseDialog.Popup
            className={cn(
              'flex max-h-[85vh] w-full flex-col overflow-hidden rounded-2xl border border-border bg-card p-6 text-card-foreground shadow-[0_12px_36px_-8px_rgba(15,23,42,0.22),0_2px_8px_rgba(15,23,42,0.08)] transition-[opacity,transform] duration-150 ease-out outline-none data-[ending-style]:scale-95 data-[ending-style]:opacity-0 data-[starting-style]:scale-95 data-[starting-style]:opacity-0',
              sizeMap[size],
              className
            )}
          >
            {children}
          </BaseDialog.Popup>
        </BaseDialog.Viewport>
      </BaseDialog.Portal>
    </BaseDialog.Root>
  )
}

export function DialogTitle({
  className,
  ...props
}: React.ComponentPropsWithoutRef<typeof BaseDialog.Title>) {
  return (
    <BaseDialog.Title
      className={cn('shrink-0 text-[16px] leading-6 font-semibold text-balance text-foreground', className)}
      {...props}
    />
  )
}

export function DialogDescription({
  className,
  ...props
}: React.ComponentPropsWithoutRef<typeof BaseDialog.Description>) {
  return (
    <BaseDialog.Description
      className={cn('mt-1.5 shrink-0 text-[13px] leading-5 text-pretty text-muted-foreground', className)}
      {...props}
    />
  )
}

export function DialogBody({ className, ...props }: React.HTMLAttributes<HTMLDivElement>) {
  return <div className={cn('mt-4 min-h-0 flex-1 overflow-y-auto pr-0.5', className)} {...props} />
}

export function DialogActions({ className, ...props }: React.HTMLAttributes<HTMLDivElement>) {
  return (
    <div
      className={cn(
        'mt-5 shrink-0 flex flex-col-reverse items-center justify-end gap-2 sm:flex-row',
        className
      )}
      {...props}
    />
  )
}
