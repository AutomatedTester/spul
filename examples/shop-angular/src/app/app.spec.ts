import { screen, within } from '@testing-library/angular';
import { openShop } from '../testing/open-shop';

describe('the shop', () => {
  it('says which page is open, and takes the keyboard to each new one', async () => {
    const { goTo } = await openShop();
    await screen.findByRole('heading', { name: 'Catalogue' });
    expect(document.body).toHaveFocus();
    await goTo('Orders');
    await screen.findByRole('heading', { name: 'Orders' });
    expect(screen.getByRole('main')).toHaveFocus();
    const menu = screen.getByRole('navigation', { name: 'Shop' });
    expect(within(menu).getByRole('link', { current: 'page' })).toHaveAccessibleName('Orders');
  });

  it('leads back from an address it does not have', async () => {
    await openShop('/no-such-page');
    expect(await screen.findByRole('heading', { name: 'Page not found' })).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Go to the catalogue' })).toHaveAttribute('href', '/');
  });
});
