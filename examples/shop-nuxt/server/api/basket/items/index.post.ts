import { addToBasket } from '../../../services/basket'

export default defineShopHandler(async (event) => {
  const item = await readChecked(event, addSchema)
  const { id, basket } = await addToBasket(useDb(), getBasketId(event), item, new Date())
  setBasketId(event, id)
  return basket
})
