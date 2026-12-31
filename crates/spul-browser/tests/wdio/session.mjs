// A stock WebdriverIO script in BiDi mode. Nothing here knows about Spul:
// the test passes Spul's endpoint as the WebDriver server.
//
//   node session.mjs <host> <port> <page url>
import { remote } from 'webdriverio';

const [hostname, port, url] = process.argv.slice(2);
const spuls = process.env.SPUL_BROWSER ?? 'chrome';
const name = spuls === 'edge' ? 'MicrosoftEdge' : spuls;
const browser = await remote({
  hostname,
  port: Number(port),
  logLevel: 'warn',
  // The browser Spul is configured with; Spul runs that one.
  capabilities: { browserName: name, webSocketUrl: true },
});
if (!browser.isBidi) throw new Error('WebdriverIO did not start a BiDi session');

await browser.url(url);
const heading = await browser.$('h1');
console.log(JSON.stringify({ title: await browser.getTitle(), heading: await heading.getText() }));
await browser.$('button').click();
await browser.deleteSession();
