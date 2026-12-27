import { readBasket } from '../../services/basket'

export default defineShopHandler(event => readBasket(useDb(), getBasketId(event)))
