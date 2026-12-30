import { homeMarkdown } from "../lib/markdown.ts";

export const GET = () => new Response(homeMarkdown());
