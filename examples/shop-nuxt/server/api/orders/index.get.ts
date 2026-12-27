import { listOrders } from '../../services/orders'

export default defineShopHandler(() => listOrders(useDb()))
