import { useId, type ComponentProps } from 'react'

type TextFieldProps = ComponentProps<'input'> & { label: string; error?: string }

/** A labelled input, with what is wrong with it underneath. */
export function TextField({ label, error, className = '', ...props }: TextFieldProps) {
  const id = useId()
  return (
    <div className={className}>
      <label htmlFor={id} className="mb-1 block text-sm font-semibold">
        {label}
      </label>
      <input
        id={id}
        aria-invalid={error !== undefined}
        aria-describedby={error === undefined ? undefined : `${id}-error`}
        className="w-full rounded-lg border border-pine-900/30 bg-white px-3 py-2 aria-invalid:border-brick"
        {...props}
      />
      {error !== undefined && <FieldError id={`${id}-error`}>{error}</FieldError>}
    </div>
  )
}

export function FieldError(props: ComponentProps<'p'>) {
  return <p className="mt-1 text-sm font-medium text-brick" {...props} />
}
