import * as React from 'react'
import { cn } from '../../lib/utils'

export function Field({ className, ...props }: React.HTMLAttributes<HTMLDivElement>) {
  return <div {...props} className={cn('space-y-1.5', className)} />
}

export function Label({ className, ...props }: React.LabelHTMLAttributes<HTMLLabelElement>) {
  return (
    <label
      {...props}
      className={cn('block text-xs font-medium text-foreground select-none', className)}
    />
  )
}
