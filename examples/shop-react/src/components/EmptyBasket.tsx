import { Link } from 'react-router'

export function EmptyBasket() {
  return (
    <>
      <p className="mb-4">Your basket is empty.</p>
      <Link to="/" className="font-semibold text-pine-700 underline">
        Find something to brew
      </Link>
    </>
  )
}
