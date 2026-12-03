import { Select as BaseSelect } from '@base-ui/react/select'
import { Check, ChevronDown } from 'lucide-react'
import { cn } from '../../lib/utils'

const EMPTY_SENTINEL = '__sevo_select_empty__'

export interface SelectOptionItem {
  value: string
  label: string
  description?: string
  disabled?: boolean
}

export interface UiSelectProps {
  value: string
  onValueChange: (value: string) => void
  options: SelectOptionItem[]
  placeholder?: string
  disabled?: boolean
  size?: 'xs' | 'sm' | 'default'
  ariaLabel?: string
  title?: string
  className?: string
  contentClassName?: string
  align?: 'start' | 'center' | 'end'
}

export function UiSelect({
  value,
  onValueChange,
  options,
  placeholder = '请选择',
  disabled = false,
  size = 'sm',
  ariaLabel,
  title,
  className,
  contentClassName,
  align = 'start',
}: UiSelectProps) {
  const internalValue = value === '' ? EMPTY_SENTINEL : value
  const selectedOption = options.find((opt) => opt.value === value)
  const displayLabel = selectedOption?.label ?? placeholder

  const sizeClasses =
    size === 'xs'
      ? 'h-6.5 rounded-md px-2 text-[11.5px]'
      : size === 'sm'
        ? 'h-7.5 rounded-lg px-2.5 text-xs'
        : 'h-8.5 rounded-lg px-3 text-xs'

  return (
    <BaseSelect.Root
      value={internalValue}
      disabled={disabled}
      onValueChange={(next) => {
        if (next === null || next === undefined) return
        const decoded = next === EMPTY_SENTINEL ? '' : String(next)
        onValueChange(decoded)
      }}
    >
      <BaseSelect.Trigger
        aria-label={ariaLabel}
        title={title}
        className={cn(
          'inline-flex cursor-pointer items-center justify-between gap-1.5 border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 font-medium text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color,box-shadow] duration-150 hover:border-zinc-300/90 dark:hover:border-zinc-700/90 hover:bg-zinc-50/90 dark:hover:bg-zinc-800/90 hover:text-zinc-900 dark:hover:text-zinc-100 focus-visible:border-zinc-400 dark:focus-visible:border-zinc-600 focus-visible:ring-2 focus-visible:ring-zinc-900/[0.05] focus-visible:outline-none disabled:pointer-events-none disabled:opacity-45',
          sizeClasses,
          !selectedOption && 'text-zinc-400 dark:text-zinc-500',
          className
        )}
      >
        <span className="min-w-0 truncate text-left">{displayLabel}</span>
        <BaseSelect.Icon className="shrink-0 text-zinc-400 dark:text-zinc-500 transition-transform duration-150 data-[popup-open]:rotate-180">
          <ChevronDown className="size-3.5" strokeWidth={1.8} />
        </BaseSelect.Icon>
      </BaseSelect.Trigger>

      <BaseSelect.Portal>
        <BaseSelect.Positioner
          align={align}
          sideOffset={5}
          alignItemWithTrigger={false}
          className="z-[70] outline-none"
        >
          <BaseSelect.Popup
            className={cn(
              'max-h-72 min-w-[var(--anchor-width)] origin-[var(--transform-origin)] overflow-y-auto rounded-xl border border-zinc-200/85 dark:border-zinc-800/85 bg-white/98 dark:bg-zinc-900/98 p-1 shadow-[0_6px_20px_-4px_rgba(15,23,42,0.12),0_2px_6px_rgba(15,23,42,0.04)] backdrop-blur-md transition-[opacity,transform] duration-120 ease-out data-[ending-style]:scale-95 data-[ending-style]:opacity-0 data-[starting-style]:scale-95 data-[starting-style]:opacity-0',
              contentClassName
            )}
          >
            <BaseSelect.List className="space-y-0.5 outline-none">
              {options.map((opt) => {
                const encoded = opt.value === '' ? EMPTY_SENTINEL : opt.value
                return (
                  <BaseSelect.Item
                    key={encoded}
                    value={encoded}
                    disabled={opt.disabled}
                    className="group flex cursor-pointer items-center justify-between gap-2.5 rounded-lg px-2.5 py-1.5 text-xs text-zinc-700 dark:text-zinc-300 outline-none select-none transition-colors data-[disabled]:pointer-events-none data-[disabled]:opacity-40 data-[highlighted]:bg-zinc-900/[0.055] dark:bg-white/[0.04] data-[highlighted]:text-zinc-950 dark:data-[highlighted]:text-zinc-50 data-[selected]:font-medium data-[selected]:text-zinc-950 dark:data-[selected]:text-zinc-50"
                  >
                    <div className="min-w-0 flex-1">
                      <BaseSelect.ItemText className="block truncate">
                        {opt.label}
                      </BaseSelect.ItemText>
                      {opt.description && (
                        <span className="mt-0.5 block truncate text-[11px] font-normal text-zinc-400 dark:text-zinc-500">
                          {opt.description}
                        </span>
                      )}
                    </div>
                    <BaseSelect.ItemIndicator className="shrink-0 text-zinc-800 dark:text-zinc-200">
                      <Check className="size-3.5" strokeWidth={2.2} />
                    </BaseSelect.ItemIndicator>
                  </BaseSelect.Item>
                )
              })}
            </BaseSelect.List>
          </BaseSelect.Popup>
        </BaseSelect.Positioner>
      </BaseSelect.Portal>
    </BaseSelect.Root>
  )
}

export { BaseSelect as SelectPrimitive }
