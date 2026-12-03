import * as React from 'react'
import { cn } from '../../lib/utils'

export interface InputProps extends React.InputHTMLAttributes<HTMLInputElement> {}

export const Input = React.forwardRef<HTMLInputElement, InputProps>(
  ({ className, type = 'text', ...props }, ref) => {
    return (
      <input
        ref={ref}
        type={type}
        className={cn(
          'flex h-8.5 w-full min-w-0 rounded-lg border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 px-2.5 text-xs text-zinc-900 dark:text-zinc-100 shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[border-color,box-shadow] duration-150 placeholder:text-zinc-400 dark:placeholder:text-zinc-500 focus:border-zinc-400 dark:focus:border-zinc-600 focus:ring-2 focus:ring-zinc-900/[0.05] focus:outline-none disabled:cursor-not-allowed disabled:bg-zinc-100/70 dark:disabled:bg-zinc-800/70 disabled:opacity-55',
          className
        )}
        {...props}
      />
    )
  }
)
Input.displayName = 'Input'
