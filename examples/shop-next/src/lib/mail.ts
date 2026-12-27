import type { ReactElement } from "react";
import { render } from "react-email";
import { Resend } from "resend";

interface Mail {
  to: string;
  subject: string;
  body: ReactElement;
  /** Two sends with the same key are one email. */
  idempotencyKey: string;
}

export async function sendMail({ to, subject, body, idempotencyKey }: Mail) {
  const from =
    process.env.MAIL_FROM ?? "Candlemaker Coffee <orders@candlemaker.example>";
  const [html, text] = await Promise.all([
    render(body),
    render(body, { plainText: true }),
  ]);

  if (process.env.MAIL_TO === "console") {
    console.log(`To: ${to}\nSubject: ${subject}\n\n${text}`);
    return;
  }

  const key = process.env.RESEND_API_KEY;
  if (!key) throw new Error("RESEND_API_KEY is not set");

  const { error } = await new Resend(key).emails.send(
    { from, to, subject, html, text },
    { idempotencyKey },
  );
  if (error) throw new Error(`Resend: ${error.message}`);
}
