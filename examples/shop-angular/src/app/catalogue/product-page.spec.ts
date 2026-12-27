import { screen } from '@testing-library/angular';
import { openShop, openShopWith } from '../../testing/open-shop';

describe("a product's page", () => {
  it('puts as many as were asked for in the basket', async () => {
    const { user } = await openShop('/products/enamel-mug');
    expect(await screen.findByRole('heading', { level: 1 })).toHaveTextContent('Enamel mug');
    expect(document.title).toBe('Enamel mug · Larkrise Coffee');
    const quantity = screen.getByRole('spinbutton', { name: 'Quantity' });
    expect(quantity).toHaveValue(1);
    await user.clear(quantity);
    await user.type(quantity, '3');
    await user.click(screen.getByRole('button', { name: 'Add to basket' }));
    await vi.waitFor(() =>
      expect(screen.getByRole('status')).toHaveTextContent('Added 3 × Enamel mug to your basket.'),
    );
    const link = screen.getByRole('link', { name: 'Basket' });
    expect(link).toHaveTextContent('3');
    expect(link).toHaveAccessibleDescription('3 in it');
  });

  it.each(['0', '100', '1.5', ''])('does not take a quantity of "%s"', async (typed) => {
    const { api, user } = await openShop('/products/enamel-mug');
    const quantity = await screen.findByRole('spinbutton');
    await user.clear(quantity);
    if (typed) await user.type(quantity, typed);
    await user.click(screen.getByRole('button', { name: 'Add to basket' }));
    expect(await screen.findByText('Choose a quantity from 1 to 99.')).toBeInTheDocument();
    expect(quantity).toBeInvalid();
    expect(api.carts.size).toBe(0);
  });

  it('says when the basket holds as many as it can', async () => {
    const { user } = await openShopWith({ MUG: 99 }, '/products/enamel-mug');
    await user.click(await screen.findByRole('button', { name: 'Add to basket' }));
    expect(await screen.findByText('A basket holds at most 99 of one product.')).toBeVisible();
  });

  it('says when it could not be added, and can be asked again', async () => {
    const { api, user } = await openShop('/products/enamel-mug');
    api.cut('POST /api/carts');
    const add = await screen.findByRole('button', { name: 'Add to basket' });
    await user.click(add);
    expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong.');
    api.restore();
    await user.click(add);
    await vi.waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('Added 1'));
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('starts a new basket when the old one was paid for', async () => {
    const { api, user } = await openShopWith({ MUG: 1 }, '/products/house-blend-beans');
    api.payElsewhere('1');
    await user.click(await screen.findByRole('button', { name: 'Add to basket' }));
    await vi.waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('Added 1'));
    expect([...api.carts.get('2')!.items]).toEqual([['BEANS-250', 1]]);
  });

  it('is not found when there is no such product', async () => {
    const { user } = await openShop('/products/teapot');
    expect(await screen.findByRole('heading', { name: 'Page not found' })).toBeInTheDocument();
    expect(document.title).toBe('Page not found · Larkrise Coffee');
    await user.click(screen.getByRole('link', { name: 'Go to the catalogue' }));
    expect(await screen.findByRole('heading', { name: 'Catalogue' })).toBeInTheDocument();
  });
});
