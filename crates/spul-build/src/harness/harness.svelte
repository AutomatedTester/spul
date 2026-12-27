<script>
  let { component: Component, props, wrapper: Wrapper } = $props();
</script>

{#if Wrapper}
  <Wrapper><Component {...props} /></Wrapper>
{:else}
  <Component {...props} />
{/if}
