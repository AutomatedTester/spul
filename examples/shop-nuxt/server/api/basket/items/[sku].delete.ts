import { removeLine } from '../../../services/basket'

export default defineShopHandler(event =>
  removeLine(useDb(), getBasketId(event), getRouterParam(event, 'sku', { decode: true })!))
