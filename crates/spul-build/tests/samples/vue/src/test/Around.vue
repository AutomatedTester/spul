<script lang="ts">
import { defineComponent, getCurrentInstance } from "vue";
import { cart } from "@/cart";

const Around = defineComponent({
  setup() {
    getCurrentInstance()!.appContext.app.use(cart);
  },
});
// As component libraries do, so that an app can register it.
export default Object.assign(Around, { install() {} });
</script>

<template>
  <main><slot /></main>
</template>
