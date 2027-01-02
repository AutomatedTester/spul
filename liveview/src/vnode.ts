// A tiny virtual DOM: the view is a pure function from state to VNodes, so it
// can be tested without a browser, and dom.ts turns it into real elements.

export type Stream = "action" | "tree" | "network" | "log" | "clock" | "frame" | "service" | "span";

/** What a click asks the app to do. */
export type Msg = { type: "run"; id: string } | { type: "event"; seq: number } | { type: "stream"; stream: Stream };

export type AttrValue = string | number | boolean | undefined;

export interface VNode {
  tag: string;
  attrs: Record<string, AttrValue>;
  /** Sent when the element is clicked (or, for a checkbox, changed). */
  onClick?: Msg;
  children: Child[];
}

export type Child = VNode | string;

export type ChildArg = Child | ChildArg[] | null | undefined | false;

export type Attrs = { [name: string]: AttrValue | Msg; onClick?: Msg };

export function h(tag: string, attrs: Attrs = {}, ...children: ChildArg[]): VNode {
  const { onClick, ...rest } = attrs;
  const node: VNode = { tag, attrs: rest as Record<string, AttrValue>, children: flatten(children) };
  if (onClick) node.onClick = onClick;
  return node;
}

function flatten(children: ChildArg[]): Child[] {
  const out: Child[] = [];
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    if (Array.isArray(child)) out.push(...flatten(child));
    else out.push(child);
  }
  return out;
}

/** An id-safe form of any string. */
export const idPart = (s: string): string => s.replace(/[^\w-]/g, (c) => `_${c.codePointAt(0)!.toString(16)}`);
