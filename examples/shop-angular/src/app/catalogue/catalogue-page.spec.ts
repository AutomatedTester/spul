import { screen, within } from '@testing-library/angular';
import { FakeApi } from '../../testing/fake-api';
import { openShop } from '../../testing/open-shop';

describe('the catalogue', () => {
  it('lists each product with its price', async () => {
    await openShop();
    const list = await screen.findByRole('list', { name: 'Products' });
    const [beans, mug] = within(list).getAllByRole('listitem');
    expect(within(beans).getByRole('link')).toHaveAccessibleName('House blend beans, 250 g');
    expect(beans).toHaveTextContent('£8.50');
    expect(within(mug).getByRole('link', { name: 'Enamel mug' })).toHaveAttribute(
      'href',
      '/products/enamel-mug',
    );
    expect(document.title).toBe('Catalogue · Larkrise Coffee');
  });

  it('says that it is loading', async () => {
    const api = new FakeApi();
    const answer = api.hold('GET /api/products');
    await openShop('/', api);
    expect(await screen.findByRole('progressbar', { name: 'Loading' })).toBeInTheDocument();
    answer();
    expect(await screen.findByRole('link', { name: 'Enamel mug' })).toBeInTheDocument();
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument();
  });

  it('searches, keeping what was found until there is an answer', async () => {
    const { api, user } = await openShop();
    await screen.findByRole('link', { name: 'House blend beans, 250 g' });
    const answer = api.hold('GET /api/products');
    await user.type(screen.getByRole('searchbox', { name: 'Search products' }), 'mug{Enter}');
    expect(screen.getByRole('link', { name: 'House blend beans, 250 g' })).toBeInTheDocument();
    answer();
    await vi.waitFor(() =>
      expect(screen.queryByRole('link', { name: 'House blend beans, 250 g' })).toBeNull(),
    );
    expect(screen.getByRole('link', { name: 'Enamel mug' })).toBeInTheDocument();
  });

  it('takes a search from the address, and says when it finds nothing', async () => {
    await openShop('/?q=teapot');
    expect(await screen.findByText('No products match “teapot”.')).toBeInTheDocument();
    expect(screen.getByRole('searchbox')).toHaveValue('teapot');
  });

  it('can be tried again when the shop cannot be reached', async () => {
    const api = new FakeApi();
    api.cut('GET /api/products');
    const { user } = await openShop('/', api);
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Something went wrong. Try again in a moment.',
    );
    api.restore();
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByRole('link', { name: 'Enamel mug' })).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('searches for the first when the address has several', async () => {
    await openShop('/?q=mug&q=beans');
    expect(await screen.findByRole('link', { name: 'Enamel mug' })).toBeInTheDocument();
    expect(screen.queryByRole('link', { name: /beans/ })).not.toBeInTheDocument();
  });
});
