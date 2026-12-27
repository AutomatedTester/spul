import { z } from "zod";

/** A line of text from a form, without the null characters Postgres refuses. */
export const text = z
  .string()
  .overwrite((value) => value.replaceAll("\0", ""))
  .trim();
