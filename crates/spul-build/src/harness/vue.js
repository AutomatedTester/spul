// Spul's harness for Vue: mounts a component as an app's entry point does.
import { createApp, h } from "vue";

let app;

// What `app.use` takes. Component libraries give their components an
// `install` too.
function isPlugin(it) {
  return typeof it?.install === "function" && !it.setup && !it.render && !it.template;
}

export function mount(at, component, props, wrapper) {
  const around = isPlugin(wrapper) ? undefined : wrapper;
  app = around ? createApp(() => h(around, null, () => h(component, props))) : createApp(component, props);
  if (wrapper && !around) app.use(wrapper);
  // Vue logs what a component throws and goes on. While it mounts, that
  // fails the mount; after it, Vue does what it does in the app.
  let thrown;
  const { errorHandler } = app.config;
  app.config.errorHandler = (error) => {
    thrown ??= { error };
  };
  app.mount(at);
  app.config.errorHandler = errorHandler;
  if (thrown) throw thrown.error;
}

export function unmount() {
  app.unmount();
}
