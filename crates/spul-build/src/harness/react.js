// Spul's harness for React: mounts a component as an app's entry point does.
import { createElement, Suspense, version } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";

let root;

export function mount(at, component, props, wrapper) {
  const own = createElement(component, props);
  let mounting = true;
  let thrown;
  root = createRoot(at, {
    // An error no boundary caught. React 18 throws it from flushSync.
    onUncaughtError(error) {
      if (mounting) thrown ??= { error };
      else reportError(error);
    },
  });
  let all = wrapper ? createElement(wrapper, null, own) : own;
  // React 18 refuses to render at once what waits for something, unless a
  // boundary is there to show nothing meanwhile.
  if (parseInt(version) < 19) all = createElement(Suspense, { fallback: null }, all);
  // The first render ends here, so what it throws fails the mount.
  flushSync(() => root.render(all));
  mounting = false;
  if (thrown) throw thrown.error;
}

export function unmount() {
  root.unmount();
}
