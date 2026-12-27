import { screen } from '@testing-library/angular';
import { UserEvent } from '@testing-library/user-event';
import { openShopWith } from '../../testing/open-shop';

const HOME = {
  'Full name': 'Sam Taylor',
  Address: '12 Candlemaker Row',
  'Town or city': 'Edinburgh',
  Postcode: 'eh1 2qe',
};

async function fillIn(user: UserEvent, delivery: Record<string, string> = HOME) {
  for (const [name, value] of Object.entries(delivery)) {
    await user.type(await screen.findByRole('textbox', { name }), value);
  }
}
const pay = () => screen.findByRole('button', { name: 'Pay £10.20' });
const card = (name: string) => screen.findByRole('radio', { name });
const VISA = 'Visa ending 4242, expires 12/2030';

const checkout = () => openShopWith({ 'BEANS-250': 1 }, '/checkout');

describe('checking out', () => {
  it('names each thing that is missing, once, and goes to the first', async () => {
    const { api, user } = await checkout();
    await user.click(await pay());
    for (const sentence of [
      'Enter your full name.',
      'Enter your address.',
      'Enter your town or city.',
      'Enter your postcode.',
      'Choose a card.',
    ]) {
      expect(await screen.findByText(sentence)).toBeInTheDocument();
    }
    const name = screen.getByRole('textbox', { name: 'Full name' });
    expect(name).toBeInvalid();
    expect(name).toHaveFocus();
    expect(name).toHaveAccessibleDescription('Enter your full name.');
    expect(api.asked).not.toContain('POST /api/carts/1/checkout');
  });

  it('wants a whole postcode, and more than spaces', async () => {
    const { user } = await checkout();
    await fillIn(user, { ...HOME, 'Full name': '   ', Postcode: 'EH1' });
    await user.click(await card(VISA));
    await user.click(await pay());
    expect(await screen.findByText('Enter your full name.')).toBeInTheDocument();
    expect(
      await screen.findByText('Enter a full UK postcode, such as EH1 1YZ.'),
    ).toBeInTheDocument();
    expect(screen.getByRole('textbox', { name: 'Address' })).toHaveValue('12 Candlemaker Row');
  });

  it('places one order, thanks for it once, and ends the basket', async () => {
    const { api, user, goTo } = await checkout();
    await fillIn(user);
    await user.click(await card(VISA));
    const answer = api.hold('POST /api/carts/1/checkout');
    await user.click(await pay());
    expect(await pay()).toHaveAttribute('aria-disabled', 'true');
    await user.click(await pay());
    answer();
    expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent('Thank you. Your order is confirmed.');
    expect(api.orders).toHaveLength(1);
    expect(api.orders[0].delivery?.postcode).toBe('EH1 2QE');
    await goTo('Orders');
    await user.click(await screen.findByRole('link', { name: 'Order 1001' }));
    expect(await screen.findByText('Placed on 1 January 2026.')).toBeInTheDocument();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    await goTo('Basket');
    expect(await screen.findByText('Your basket is empty.')).toBeInTheDocument();
  });

  it('ends the basket, and stays where the customer went, when the answer comes late', async () => {
    const { api, user, goTo } = await checkout();
    await fillIn(user);
    await user.click(await card(VISA));
    const answer = api.hold('POST /api/carts/1/checkout');
    await user.click(await pay());
    await goTo('Catalogue');
    await screen.findByRole('heading', { name: 'Catalogue' });
    answer();
    await vi.waitFor(() =>
      expect(localStorage.getItem('larkrise.basket')).toContain('"cart":null'),
    );
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('Catalogue');
  });

  it('declines an expired card, keeps what was typed, and takes another', async () => {
    const { user } = await checkout();
    await fillIn(user);
    await user.click(await card('Visa ending 0005, expired 11/2025'));
    await user.click(await pay());
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Your Visa ending 0005 expired in 11/2025. Choose another card.',
    );
    expect(screen.getByRole('textbox', { name: 'Full name' })).toHaveValue('Sam Taylor');
    await user.click(await card(VISA));
    await user.click(await pay());
    expect(await screen.findByText('Paid £10.20 with Visa ending 4242.')).toBeInTheDocument();
  });

  it('shows what the API finds wrong beside its field', async () => {
    const { api, user } = await checkout();
    api.refuse('POST /api/carts/1/checkout', 422, { error: 'bad_delivery', fields: ['postcode'] });
    await fillIn(user);
    await user.click(await card(VISA));
    await user.click(await pay());
    expect(
      await screen.findByText('Enter a full UK postcode, such as EH1 1YZ.'),
    ).toBeInTheDocument();
    const postcode = screen.getByRole('textbox', { name: 'Postcode' });
    expect(postcode).toBeInvalid();
    await user.clear(postcode);
    await user.type(postcode, 'EH1 1YZ');
    await user.click(await pay());
    expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeInTheDocument();
  });

  it('can be tried again after a failure, and leads to the order if that had been placed', async () => {
    const { api, user } = await checkout();
    await fillIn(user);
    await user.click(await card(VISA));
    api.cut('POST /api/carts/1/checkout');
    await user.click(await pay());
    expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong.');
    api.restore();
    api.payElsewhere('1');
    await user.click(await pay());
    expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeInTheDocument();
    expect(api.orders).toHaveLength(1);
  });

  it('has nothing to pay for when the basket is empty', async () => {
    await openShopWith({}, '/checkout');
    expect(await screen.findByText('Your basket is empty.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Pay/ })).not.toBeInTheDocument();
  });

  it('goes to the cards when only a card is missing', async () => {
    const { user } = await checkout();
    await fillIn(user);
    await user.click(await pay());
    const cards = await screen.findByRole('radiogroup', { name: 'Pay with' });
    expect(cards).toHaveAccessibleDescription('Choose a card.');
    expect(cards).toHaveAttribute('aria-invalid', 'true');
    expect(await card(VISA)).toHaveFocus();
  });

  it('pays only the total it shows', async () => {
    const { api, user } = await checkout();
    await fillIn(user);
    await user.click(await card(VISA));
    api.carts.get('1')!.items.set('MUG', 1);
    await user.click(await pay());
    expect(await screen.findByRole('alert')).toHaveTextContent('Your basket has changed.');
    expect(api.orders).toHaveLength(0);
    await user.click(screen.getByRole('button', { name: 'Pay £24.60' }));
    expect(await screen.findByText('Paid £24.60 with Visa ending 4242.')).toBeInTheDocument();
  });

  it('never says the basket is empty on its way to the order', async () => {
    const { user } = await checkout();
    await fillIn(user);
    await user.click(await card(VISA));
    let saidEmpty = false;
    const watcher = new MutationObserver(() => {
      saidEmpty ||= document.body.textContent.includes('Your basket is empty.');
    });
    watcher.observe(document.body, { childList: true, subtree: true });
    await user.click(await pay());
    await screen.findByRole('heading', { name: 'Order 1001' });
    watcher.disconnect();
    expect(saidEmpty).toBe(false);
  });
});
