import { screen, within } from '@testing-library/angular';
import { FakeApi } from '../../testing/fake-api';
import { openShop } from '../../testing/open-shop';

function withOrders(count: number): FakeApi {
  const api = new FakeApi();
  for (let n = 1; n <= count; n++) {
    api.carts.set(String(n), { items: new Map([['MUG', n]]), code: null });
    api.payElsewhere(String(n));
  }
  return api;
}

describe('orders', () => {
  it('has none at first', async () => {
    await openShop('/orders');
    expect(await screen.findByText('You have not ordered anything yet.')).toBeInTheDocument();
  });

  it('lists them, newest first', async () => {
    await openShop('/orders', withOrders(2));
    const list = await screen.findByRole('list', { name: 'Your orders' });
    const [newest, oldest] = within(list).getAllByRole('listitem');
    expect(within(newest).getByRole('link', { name: 'Order 1002' })).toBeInTheDocument();
    expect(newest).toHaveTextContent('£28.80');
    // In UTC, whatever the reader's own time zone makes of 23:30.
    expect(within(oldest).getByText('1 January 2026')).toBeInTheDocument();
  });

  it('shows one, and where its receipt is', async () => {
    const api = withOrders(1);
    const { user, goTo } = await openShop('/orders/1001', api);
    expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeInTheDocument();
    expect(document.title).toBe('Order 1001 · Larkrise Coffee');
    expect(screen.getByText('Paid £14.40 with Visa ending 4242.')).toBeInTheDocument();
    expect(screen.getByText('A receipt is on its way to sam@example.com.')).toBeInTheDocument();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    api.orders[0].email.status = 'sent';
    await goTo('Orders');
    await user.click(await screen.findByRole('link', { name: 'Order 1001' }));
    expect(await screen.findByText('A receipt was sent to sam@example.com.')).toBeInTheDocument();
  });

  it('is not found when there is no such order', async () => {
    await openShop('/orders/7');
    expect(await screen.findByRole('heading', { name: 'Page not found' })).toBeInTheDocument();
  });

  it('can be tried again when the shop cannot be reached', async () => {
    const api = withOrders(1);
    api.cut('GET /api/orders/1001');
    const { user } = await openShop('/orders/1001', api);
    await screen.findByRole('alert');
    api.restore();
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeInTheDocument();
  });
});
