import { getProduct } from '../../services/products'

export default defineShopHandler(event => getProduct(useDb(), getRouterParam(event, 'slug', { decode: true })!))
