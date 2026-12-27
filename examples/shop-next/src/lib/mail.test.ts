import { createElement } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { sendMail } from "./mail";

const mail = {
  to: "sam@example.com",
  subject: "Your receipt",
  body: createElement("p", null, "Thank you."),
  idempotencyKey: "receipt-1001",
};
const fetch = vi.fn<typeof globalThis.fetch>();

beforeEach(() => {
  vi.stubGlobal("fetch", fetch);
  vi.stubEnv("RESEND_API_KEY", "re_test");
});
afterEach(() => {
  fetch.mockReset();
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

test("an email goes out through Resend, as text and as HTML", async () => {
  fetch.mockResolvedValue(Response.json({ id: "1" }));
  await sendMail(mail);

  const [url, init] = fetch.mock.calls[0];
  expect(url).toBe("https://api.resend.com/emails");
  expect(new Headers(init?.headers).get("idempotency-key")).toBe(
    "receipt-1001",
  );
  expect(JSON.parse(String(init?.body))).toMatchObject({
    to: "sam@example.com",
    subject: "Your receipt",
    text: "Thank you.",
    html: expect.stringContaining("<p>Thank you.</p>"),
  });
});

test("an email Resend refuses is an error, so its job is tried again", async () => {
  fetch.mockResolvedValue(
    Response.json(
      { name: "internal_server_error", message: "Down" },
      { status: 500 },
    ),
  );
  await expect(sendMail(mail)).rejects.toThrow("Resend: Down");
});

test("a shop with no key does not pretend to have sent anything", async () => {
  vi.stubEnv("RESEND_API_KEY", "");
  await expect(sendMail(mail)).rejects.toThrow("RESEND_API_KEY is not set");
});

test("a receipt is printed only when that is asked for", async () => {
  vi.stubEnv("MAIL_TO", "console");
  const log = vi.spyOn(console, "log").mockImplementation(() => {});
  await sendMail(mail);
  expect(log).toHaveBeenCalledWith(expect.stringContaining("Thank you."));
  expect(fetch).not.toHaveBeenCalled();
});
