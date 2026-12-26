// Spul's harness for Svelte: mounts a component as an app's entry point does.
import { flushSync, mount as start, unmount as stop } from "svelte";
import Harness from "spul:harness.svelte";

let mounted;

export function mount(at, component, props, wrapper) {
  mounted = start(Harness, { target: at, props: { component, props, wrapper } });
  // Its effects run here, so what they throw fails the mount.
  flushSync();
}

export async function unmount() {
  await stop(mounted);
}
