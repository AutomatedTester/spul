<script lang="ts">
  import type { Snippet } from "svelte";
  import { provideCart } from "../cart.svelte";

  let { children }: { children: Snippet } = $props();
  provideCart();
</script>

{@render children()}
