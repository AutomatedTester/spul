import { errorsMarkdown } from "../../lib/markdown.ts";

export const GET = () => new Response(errorsMarkdown());
