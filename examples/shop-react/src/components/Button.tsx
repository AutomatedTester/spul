import type { ComponentProps, MouseEvent } from 'react'

const looks = {
  primary: 'bg-pine-900 px-5 py-2.5 font-semibold text-white hover:bg-pine-700',
  quiet: 'border border-pine-900/25 px-3 py-1.5 text-sm font-medium hover:border-pine-900 hover:bg-pine-50',
}

type ButtonProps = ComponentProps<'button'> & {
  look?: keyof typeof looks
  /** Whether what it does is still being done. Pressing it then does nothing,
   * but it keeps the keyboard's focus, which a disabled button loses. */
  isBusy?: boolean
}

export function Button({ look = 'primary', type = 'button', className = '', isBusy, onClick, ...props }: ButtonProps) {
  function press(event: MouseEvent<HTMLButtonElement>) {
    if (isBusy) event.preventDefault()
    else onClick?.(event)
  }

  return (
    <button
      type={type}
      aria-disabled={isBusy || undefined}
      onClick={press}
      className={`cursor-pointer rounded-lg transition-colors disabled:cursor-default disabled:opacity-50 aria-disabled:cursor-default aria-disabled:opacity-50 ${looks[look]} ${className}`}
      {...props}
    />
  )
}
