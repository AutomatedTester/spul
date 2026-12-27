import { changeQuantity } from '../../../services/basket'

export default defineShopHandler(async (event) => {
  const { by } = await readChecked(event, changeSchema)
  return changeQuantity(useDb(), getBasketId(event), getRouterParam(event, 'sku', { decode: true })!, by)
})
