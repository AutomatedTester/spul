import { removeCode } from '../../services/basket'

export default defineShopHandler(event => removeCode(useDb(), getBasketId(event)))
