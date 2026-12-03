import * as React from 'react'
import { Switch as BaseSwitch } from '@base-ui/react/switch'
import { cn } from '../../lib/utils'

export interface SwitchProps {
  checked: boolean
  onCheckedChange?: (checked: boolean) => void
  onChange?: (checked: boolean) => void
  disabled?: boolean
  color?: 'dark/zinc' | 'emerald'
  className?: string
  'aria-label'?: string
}

export const Switch = React.forwardRef<HTMLButtonElement, SwitchProps>(
  (
    { checked, onCheckedChange, onChange, disabled, color = 'dark/zinc', className, ...props },
    ref
  ) => {
    const isPrimaryChecked = checked && color !== 'emerald'

    return (
      <BaseSwitch.Root
        ref={ref}
        checked={checked}
        disabled={disabled}
        onCheckedChange={(next) => {
          onCheckedChange?.(next)
          onChange?.(next)
        }}
        className={cn(
          'group relative inline-flex h-5 w-9 shrink-0 cursor-pointer items-center rounded-full border border-transparent p-0.5 transition-colors duration-150 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:cursor-not-allowed disabled:opacity-45',
          checked
            ? color === 'emerald'
              ? 'bg-emerald-600 dark:bg-emerald-500'
              : 'bg-primary'
            : 'bg-zinc-200/95 hover:bg-zinc-300/90 dark:bg-zinc-700 dark:hover:bg-zinc-600',
          className
        )}
        {...props}
      >
        <BaseSwitch.Thumb
          className={cn(
            'pointer-events-none block size-4 rounded-full shadow-[0_1px_2px_rgba(15,23,42,0.22)] transition-transform duration-150 ease-out',
            isPrimaryChecked
              ? 'bg-primary-foreground'
              : 'bg-white dark:bg-zinc-100',
            checked ? 'translate-x-4' : 'translate-x-0'
          )}
        />
      </BaseSwitch.Root>
    )
  }
)
Switch.displayName = 'Switch'
