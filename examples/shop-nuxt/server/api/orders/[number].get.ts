import { getOrder } from '../../services/orders'
import { Refusal } from '../../services/refusal'

export default defineShopHandler(async (event) => {
  const number = getRouterParam(event, 'number')!
  if (!/^\d{1,9}$/.test(number)) throw new Refusal(404, { reason: 'unknown_order' })
  return getOrder(useDb(), Number(number))
})
