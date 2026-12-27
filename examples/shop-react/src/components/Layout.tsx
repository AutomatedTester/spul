import { Link, NavLink, Outlet, ScrollRestoration } from 'react-router'
import { useBasket } from '../api/basket'

const navLink = 'rounded-md px-3 py-1.5 font-medium hover:bg-white/10 aria-[current=page]:bg-white/15'

export function Layout() {
  const { basket } = useBasket()
  const count = basket?.quote.lines.reduce((sum, line) => sum + line.quantity, 0) ?? 0
  return (
    <div className="flex min-h-dvh flex-col">
      <header className="bg-pine-900 text-white">
        <div className="mx-auto flex max-w-5xl flex-wrap items-center gap-x-6 gap-y-2 px-4 py-4">
          <Link to="/" className="mr-auto text-xl font-bold tracking-tight">
            Slow Morning<span className="text-honey"> Coffee</span>
          </Link>
          <nav aria-label="Shop" className="-mx-3 flex gap-1">
            <NavLink to="/" end className={navLink}>
              Catalogue
            </NavLink>
            <NavLink to="/basket" className={navLink}>
              Basket
              {count > 0 && (
                <span
                  aria-hidden="true"
                  className="ml-2 rounded-full bg-honey px-2 py-0.5 text-sm font-bold text-pine-950 tabular-nums"
                >
                  {count}
                </span>
              )}
            </NavLink>
            <NavLink to="/orders" className={navLink}>
              Orders
            </NavLink>
          </nav>
        </div>
      </header>
      <main className="mx-auto w-full max-w-5xl flex-1 px-4 py-10">
        <Outlet />
      </main>
      <footer className="border-t border-pine-100 py-6 text-center text-sm text-pine-700">Signed in as Sam Taylor</footer>
      <ScrollRestoration />
    </div>
  )
}
