import * as React from 'react'
import { cva, type VariantProps } from 'class-variance-authority'
import { cn } from '../../lib/utils'

const badgeVariants = cva(
  'inline-flex items-center justify-center gap-1 rounded-md px-1.5 py-[3px] text-[11px] leading-none font-medium whitespace-nowrap',
  {
    variants: {
      tone: {
        zinc: 'bg-secondary text-muted-foreground',
        emerald:
          'bg-emerald-500/12 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-400',
        green:
          'bg-emerald-500/12 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-400',
        sky: 'bg-sky-500/12 text-sky-700 dark:bg-sky-500/15 dark:text-sky-400',
        blue: 'bg-blue-500/12 text-blue-700 dark:bg-blue-500/15 dark:text-blue-400',
        amber: 'bg-amber-500/16 text-amber-800 dark:bg-amber-400/15 dark:text-amber-300',
        red: 'bg-red-500/12 text-red-700 dark:bg-red-500/15 dark:text-red-400',
        violet:
          'bg-violet-500/12 text-violet-700 dark:bg-violet-500/15 dark:text-violet-400',
        indigo:
          'bg-indigo-500/12 text-indigo-700 dark:bg-indigo-500/15 dark:text-indigo-400',
      },
    },
    defaultVariants: {
      tone: 'zinc',
    },
  }
)

export type BadgeTone = NonNullable<VariantProps<typeof badgeVariants>['tone']>

export interface BadgeProps
  extends React.HTMLAttributes<HTMLSpanElement>,
    VariantProps<typeof badgeVariants> {}

export function Badge({ className, tone, ...props }: BadgeProps) {
  return <span className={cn(badgeVariants({ tone }), className)} {...props} />
}

export { badgeVariants }
