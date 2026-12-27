import { findProducts } from '../../services/products'

export default defineShopHandler((event) => {
  const { q } = getQuery(event)
  return findProducts(useDb(), typeof q === 'string' ? q : '')
})
