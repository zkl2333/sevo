import * as React from 'react'
import { cn } from '../../lib/utils'

export function Separator({
  soft = false,
  className,
  ...props
}: { soft?: boolean } & React.ComponentPropsWithoutRef<'hr'>) {
  return (
    <hr
      role="separator"
      {...props}
      className={cn(
        'w-full border-0 border-t',
        soft ? 'border-border/70' : 'border-border',
        className
      )}
    />
  )
}
