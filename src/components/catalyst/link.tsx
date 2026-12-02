import * as Headless from '@headlessui/react'
import React, { forwardRef } from 'react'

export const Link = forwardRef(function Link(
  props: { href?: string } & React.ComponentPropsWithoutRef<'a'> & React.ComponentPropsWithoutRef<'button'>,
  ref: React.ForwardedRef<HTMLAnchorElement | HTMLButtonElement>
) {
  if (typeof props.href === 'string') {
    const { href, ...rest } = props
    return (
      <Headless.DataInteractive>
        <a href={href} {...(rest as React.ComponentPropsWithoutRef<'a'>)} ref={ref as React.ForwardedRef<HTMLAnchorElement>} />
      </Headless.DataInteractive>
    )
  }

  return (
    <Headless.DataInteractive>
      <button
        type="button"
        {...(props as React.ComponentPropsWithoutRef<'button'>)}
        ref={ref as React.ForwardedRef<HTMLButtonElement>}
      />
    </Headless.DataInteractive>
  )
})
