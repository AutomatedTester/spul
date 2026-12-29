import { numbersMarkdown } from "../../numbers/numbers.ts";

export const GET = () => new Response(numbersMarkdown());
