import * as React from 'react'
import { Tabs as BaseTabs } from '@base-ui/react/tabs'
import { cn } from '../../lib/utils'

export function Tabs({
  className,
  ...props
}: React.ComponentPropsWithoutRef<typeof BaseTabs.Root>) {
  return <BaseTabs.Root className={cn('w-full', className)} {...props} />
}

export function TabsList({
  className,
  ...props
}: React.ComponentPropsWithoutRef<typeof BaseTabs.List>) {
  return (
    <BaseTabs.List
      className={cn(
        'inline-flex items-center rounded-lg bg-zinc-900/[0.045] dark:bg-white/[0.04] p-0.5',
        className
      )}
      {...props}
    />
  )
}

export function TabsTrigger({
  className,
  ...props
}: React.ComponentPropsWithoutRef<typeof BaseTabs.Tab>) {
  return (
    <BaseTabs.Tab
      className={cn(
        'inline-flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-xs leading-none font-medium text-zinc-500 dark:text-zinc-400 transition-[background-color,color,box-shadow] duration-150 outline-none hover:text-zinc-800 dark:hover:text-zinc-200 focus-visible:ring-2 focus-visible:ring-zinc-400/50 data-[selected]:bg-white dark:data-[selected]:bg-zinc-900 data-[selected]:text-zinc-900 dark:data-[selected]:text-zinc-100 data-[selected]:shadow-[0_1px_2px_rgba(15,23,42,0.06)]',
        className
      )}
      {...props}
    />
  )
}

export function TabsContent({
  className,
  ...props
}: React.ComponentPropsWithoutRef<typeof BaseTabs.Panel>) {
  return <BaseTabs.Panel className={cn('outline-none', className)} {...props} />
}
