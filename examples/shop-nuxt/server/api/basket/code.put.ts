import { applyCode } from '../../services/basket'

export default defineShopHandler(async (event) => {
  const { code } = await readChecked(event, codeSchema)
  return applyCode(useDb(), getBasketId(event), code)
})
