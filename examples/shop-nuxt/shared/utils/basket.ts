import { z } from 'zod'
import { formatMoney } from './format'

export const MAX_QUANTITY = 99

export const addSchema = z.object({
  sku: z.string(),
  quantity: z.int().min(1).max(MAX_QUANTITY),
})

export const changeSchema = z.object({
  /** How many more, or fewer when below zero. */
  by: z.int().min(-MAX_QUANTITY).max(MAX_QUANTITY),
})

export const codeSchema = z.object({
  code: z.string().trim().toUpperCase().min(1, 'Enter a discount code.'),
})

/** Why a code takes nothing off. */
export type CodeProblem
  = | { reason: 'unknown_code', code: string }
    | { reason: 'code_needs_more', code: string, fromCents: number }

export function describeCodeProblem(problem: CodeProblem): string {
  return problem.reason === 'unknown_code'
    ? `${problem.code} is not a discount code.`
    : `${problem.code} needs a subtotal of ${formatMoney(problem.fromCents)} or more.`
}
