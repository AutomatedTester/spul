// What a project's spul.toml names for a snapshot, for snapshots.test.ts.
import { SpulFailure, SpulToolError, type Session } from "../../src/index.ts";

export default async function signIn(session: Session): Promise<void> {
  await session.open("http://app/sign-in");
}

export async function signedIn(session: Session): Promise<void> {
  await session.open("http://app/orders");
}

export function noButton(): never {
  throw new SpulFailure('no button "Sign in"\n  candidates: none');
}

export function noBrowser(): never {
  throw new SpulToolError("the browser is gone");
}
