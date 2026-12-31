// The live view and the runs it shows, as the files that `spul view` serves.
import { readFileSync } from "node:fs";
import { liveFiles } from "../../../lib/demo.ts";

export const getStaticPaths = () => [...liveFiles()].map(([file, from]) => ({ params: { file }, props: { from } }));

export const GET = ({ props }: { props: { from: string } }) => new Response(new Uint8Array(readFileSync(props.from)));
