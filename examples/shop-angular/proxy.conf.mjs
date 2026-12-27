// Where `ng serve` sends the shop's API calls: the checkout's cart service.
export default {
  '/api': { target: process.env.API_URL ?? 'http://127.0.0.1:4001' },
};
