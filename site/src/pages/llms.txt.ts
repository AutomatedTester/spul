import { getCollection } from "astro:content";
import { LIST } from "../lib/guides.ts";
import { listedDemo, llms } from "../lib/markdown.ts";
import { listed } from "../numbers/numbers.ts";

export async function GET() {
  const guides = await getCollection("docs");
  return new Response(
    llms(
      [LIST, ...guides.map(({ id, data }) => ({ title: data.title, description: data.description ?? "", address: `/${id}/` }))]
        .sort((a, b) => a.address.localeCompare(b.address)),
      [listedDemo, listed],
    ),
  );
}
