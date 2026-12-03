import * as React from 'react'
import { cva, type VariantProps } from 'class-variance-authority'
import { cn } from '../../lib/utils'

const badgeVariants = cva(
  'inline-flex items-center justify-center gap-1 rounded-md px-1.5 py-[3px] text-[11px] leading-none font-medium whitespace-nowrap',
  {
    variants: {
      tone: {
        zinc: 'bg-zinc-900/[0.055] dark:bg-white/[0.04] text-zinc-600 dark:text-zinc-400',
        emerald: 'bg-emerald-500/[0.11] text-emerald-700 dark:text-emerald-400',
        green: 'bg-emerald-500/[0.11] text-emerald-700 dark:text-emerald-400',
        sky: 'bg-sky-500/[0.11] text-sky-700 dark:text-sky-400',
        amber: 'bg-amber-400/20 text-amber-800 dark:text-amber-400',
        red: 'bg-red-500/[0.11] text-red-700 dark:text-red-400',
        violet: 'bg-violet-500/[0.1] text-violet-700',
        indigo: 'bg-indigo-500/[0.1] text-indigo-700',
      },
    },
    defaultVariants: {
      tone: 'zinc',
    },
  }
)

export interface BadgeProps
  extends React.HTMLAttributes<HTMLSpanElement>,
    VariantProps<typeof badgeVariants> {}

export function Badge({ className, tone, ...props }: BadgeProps) {
  return <span className={cn(badgeVariants({ tone }), className)} {...props} />
}

export { badgeVariants }
