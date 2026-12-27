import { placeOrder } from '../../services/orders'
import { queueReceipt } from '../../services/receiptQueue'

export default defineShopHandler(async (event) => {
  const checkout = await readChecked(event, checkoutSchema)
  const jobs = await useJobs()
  const number = await placeOrder(useDb(), getBasketId(event), checkout, new Date(), (tx, order) =>
    queueReceipt(jobs, tx, order))
  clearBasketId(event)
  setResponseStatus(event, 201)
  return { number }
})
