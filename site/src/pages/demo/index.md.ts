import { demoMarkdown } from "../../lib/markdown.ts";

export const GET = () => new Response(demoMarkdown());
