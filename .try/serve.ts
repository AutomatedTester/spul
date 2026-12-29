import { serve } from "./registry.ts"; console.log((await serve(process.argv[2]!)).url);
