import * as React from 'react'
import { cva, type VariantProps } from 'class-variance-authority'
import { cn } from '../../lib/utils'

const buttonVariants = cva(
  'inline-flex shrink-0 cursor-pointer items-center justify-center gap-1.5 rounded-lg text-xs leading-none font-medium whitespace-nowrap transition-[background-color,border-color,color,box-shadow,opacity] duration-150 select-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-zinc-400 disabled:pointer-events-none disabled:opacity-45 [&_svg]:pointer-events-none [&_svg]:shrink-0',
  {
    variants: {
      variant: {
        default:
          'bg-zinc-900 text-white shadow-[0_1px_2px_rgba(15,23,42,0.12)] hover:bg-zinc-800 active:bg-zinc-900',
        secondary:
          'bg-zinc-900/[0.05] dark:bg-white/[0.04] text-zinc-700 dark:text-zinc-300 hover:bg-zinc-900/[0.085] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100',
        outline:
          'border border-zinc-200/85 dark:border-zinc-800/85 bg-white dark:bg-zinc-900 text-zinc-700 dark:text-zinc-300 shadow-[0_1px_2px_rgba(15,23,42,0.02)] hover:border-zinc-300/90 dark:hover:border-zinc-700/90 hover:bg-zinc-50 dark:hover:bg-zinc-800 hover:text-zinc-900 dark:hover:text-zinc-100',
        ghost: 'text-zinc-600 dark:text-zinc-400 hover:bg-zinc-900/[0.05] dark:bg-white/[0.04] hover:text-zinc-900 dark:hover:text-zinc-100',
        destructive:
          'bg-red-600 text-white shadow-[0_1px_2px_rgba(220,38,38,0.18)] hover:bg-red-500 active:bg-red-700',
      },
      size: {
        xs: 'h-6.5 rounded-md px-2 text-[11.5px]',
        sm: 'h-7.5 rounded-lg px-2.5 text-xs',
        default: 'h-8.5 rounded-lg px-3.5 text-xs',
        icon: 'size-8 rounded-lg',
        'icon-sm': 'size-7 rounded-md',
      },
    },
    defaultVariants: {
      variant: 'default',
      size: 'default',
    },
  }
)

export interface ButtonProps
  extends React.ButtonHTMLAttributes<HTMLButtonElement>,
    VariantProps<typeof buttonVariants> {}

export const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant, size, type = 'button', ...props }, ref) => {
    return (
      <button
        ref={ref}
        type={type}
        className={cn(buttonVariants({ variant, size }), className)}
        {...props}
      />
    )
  }
)
Button.displayName = 'Button'

export { buttonVariants }
