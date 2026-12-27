import { listCards } from '../services/orders'

export default defineShopHandler(() => listCards(useDb(), new Date()))
