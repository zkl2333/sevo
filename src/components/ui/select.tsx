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
          'inline-flex cursor-pointer items-center justify-between gap-1.5 border border-border bg-card font-medium text-foreground/85 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[background-color,border-color,color,box-shadow] duration-150 hover:border-foreground/20 hover:bg-accent hover:text-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/20 focus-visible:outline-none disabled:pointer-events-none disabled:opacity-45',
          sizeClasses,
          !selectedOption && 'text-muted-foreground',
          className
        )}
      >
        <span className="min-w-0 truncate text-left">{displayLabel}</span>
        <BaseSelect.Icon className="shrink-0 text-muted-foreground transition-transform duration-150 data-[popup-open]:rotate-180">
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
              'max-h-72 min-w-[var(--anchor-width)] origin-[var(--transform-origin)] overflow-y-auto rounded-xl border border-border bg-popover/98 p-1 text-popover-foreground shadow-[0_6px_20px_-4px_rgba(15,23,42,0.16),0_2px_6px_rgba(15,23,42,0.06)] backdrop-blur-md transition-[opacity,transform] duration-120 ease-out data-[ending-style]:scale-95 data-[ending-style]:opacity-0 data-[starting-style]:scale-95 data-[starting-style]:opacity-0',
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
                    className="group flex cursor-pointer items-center justify-between gap-2.5 rounded-lg px-2.5 py-1.5 text-xs text-popover-foreground/85 outline-none select-none transition-colors data-[disabled]:pointer-events-none data-[disabled]:opacity-40 data-[highlighted]:bg-accent data-[highlighted]:text-accent-foreground data-[selected]:font-medium data-[selected]:text-foreground"
                  >
                    <div className="min-w-0 flex-1">
                      <BaseSelect.ItemText className="block truncate">
                        {opt.label}
                      </BaseSelect.ItemText>
                      {opt.description && (
                        <span className="mt-0.5 block truncate text-[11px] font-normal text-muted-foreground">
                          {opt.description}
                        </span>
                      )}
                    </div>
                    <BaseSelect.ItemIndicator className="shrink-0 text-foreground">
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
