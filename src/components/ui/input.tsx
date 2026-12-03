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
          'flex h-8.5 w-full min-w-0 rounded-lg border border-border bg-card px-2.5 text-xs text-foreground shadow-[0_1px_2px_rgba(15,23,42,0.02)] transition-[border-color,box-shadow] duration-150 placeholder:text-muted-foreground/75 focus:border-ring focus:ring-2 focus:ring-ring/20 focus:outline-none disabled:cursor-not-allowed disabled:bg-muted disabled:opacity-55',
          className
        )}
        {...props}
      />
    )
  }
)
Input.displayName = 'Input'

export function InputGroup({
  className,
  children,
  ...props
}: React.HTMLAttributes<HTMLDivElement>) {
  return (
    <div
      className={cn(
        'relative flex items-center',
        '[&>[data-slot=icon]]:pointer-events-none [&>[data-slot=icon]]:absolute [&>[data-slot=icon]]:left-2.5 [&>[data-slot=icon]]:z-10 [&>[data-slot=icon]]:size-3.5 [&>[data-slot=icon]]:text-muted-foreground',
        '[&:has(>[data-slot=icon])>input]:pl-8',
        className
      )}
      {...props}
    >
      {children}
    </div>
  )
}
