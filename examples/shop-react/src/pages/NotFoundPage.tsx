import { Link } from 'react-router'
import { PageTitle } from '../components/Page'

export function NotFound() {
  return (
    <>
      <PageTitle>Page not found</PageTitle>
      <p className="mb-4">There is nothing at this address.</p>
      <Link to="/" className="font-semibold text-pine-700 underline">
        Go to the catalogue
      </Link>
    </>
  )
}
