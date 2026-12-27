// Spul's harness for Angular: mounts a component in an application of its
// own, as `bootstrapApplication` does an app's root.
import { createComponent, reflectComponentType } from "@angular/core";
import { createApplication } from "@angular/platform-browser";

let app;

export async function mount(at, component, props, config) {
  const type = reflectComponentType(component);
  if (!type) throw new Error(`${component?.name || "what the module exports"} is not an Angular component`);
  // As in a template, an input that is not there is a mistake. The type does
  // not list the inputs a component takes from its host directives.
  const inputs = type.inputs.map((input) => input.templateName);
  const unknown = component.ɵcmp?.hostDirectives ? undefined : Object.keys(props).find((name) => !inputs.includes(name));
  if (unknown !== undefined) {
    throw new Error(`<${type.selector}> has no input ${unknown}; it has ${inputs.join(", ") || "none"}`);
  }
  app = await createApplication(config);
  const mounted = createComponent(component, { environmentInjector: app.injector });
  for (const [name, value] of Object.entries(props)) mounted.setInput(name, value);
  at.append(mounted.location.nativeElement);
  app.attachView(mounted.hostView);
  // The first render ends here, so what it throws fails the mount.
  app.tick();
}

export function unmount(at) {
  const last = app;
  app = undefined;
  try {
    // It takes its views and their styles with it.
    last?.destroy();
  } finally {
    at.replaceChildren();
  }
}
