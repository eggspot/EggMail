import { onEnd } from './scope';
import { effect, untracked } from './state';
import type { Live } from './state';

export type Child = Node | string | number | bigint | boolean | null | undefined | Child[] | (() => Child);
export type Component<P> = (props: P) => Child;
export type Ref<E extends Element> = ((element: E) => void) | { current: E | null };

type Properties = Record<string, unknown>;

let given = 0;

export function uniqueId(): string {
  given += 1;
  return `part-${given}`;
}

export function createRef<E extends Element>(): { current: E | null } {
  return { current: null };
}

const SVG = 'http://www.w3.org/2000/svg';
const SVG_NAMES = new Set(['svg', 'g', 'use', 'path', 'rect', 'line', 'circle', 'polyline', 'polygon', 'text', 'tspan']);
const SET_AS_PROPERTIES = new Set(['value', 'checked', 'selected', 'indeterminate', 'muted']);
const SET_AFTER_CHILDREN = new Set(['value', 'selected']);
const NOT_ATTRIBUTES = new Set(['children', 'ref', 'key']);

export function createElement(name: string, properties: Properties): Element {
  const element = SVG_NAMES.has(name) ? document.createElementNS(SVG, name) : document.createElement(name);
  const late: [string, unknown][] = [];
  for (const [key, value] of Object.entries(properties)) {
    if (NOT_ATTRIBUTES.has(key) || value === undefined) continue;
    if (SET_AFTER_CHILDREN.has(key)) late.push([key, value]);
    else assign(element, key, value);
  }
  append(element, properties.children as Child);
  for (const [key, value] of late) assign(element, key, value);
  if (properties.ref) connect(element, properties.ref as Ref<Element>);
  return element;
}

function assign(element: Element, name: string, value: unknown): void {
  if (/^on[A-Z]/.test(name)) return listen(element, name.slice(2).toLowerCase(), value);
  if (typeof value === 'function') effect(() => setAttribute(element, name, (value as Live<unknown>)()));
  else setAttribute(element, name, value);
}

function listen(element: Element, type: string, listener: unknown): void {
  if (typeof listener !== 'function') return;
  element.addEventListener(type, (event) => untracked(() => (listener as (event: Event) => void)(event)));
}

function setAttribute(element: Element, name: string, value: unknown): void {
  if (SET_AS_PROPERTIES.has(name) && name in element) return setProperty(element, name, value);
  const isState = name.startsWith('aria-') || name.startsWith('data-');
  if (value === null || value === undefined || (value === false && !isState)) element.removeAttribute(name);
  else element.setAttribute(name, value === true && !isState ? '' : String(value));
}

function setProperty(element: Element, name: string, value: unknown): void {
  const target = element as unknown as Record<string, unknown>;
  const wanted = name === 'value' ? String(value ?? '') : value === true;
  if (target[name] !== wanted) target[name] = wanted;
}

function connect(element: Element, ref: Ref<Element>): void {
  if (typeof ref === 'function') return ref(element);
  ref.current = element;
  onEnd(() => {
    if (ref.current === element) ref.current = null;
  });
}

export function append(parent: ParentNode & Node, child: Child): void {
  if (Array.isArray(child)) {
    for (const each of child) append(parent, each);
  } else if (typeof child === 'function') {
    const end = document.createTextNode('');
    parent.appendChild(end);
    follow(end, child);
  } else {
    const node = nodeOf(child);
    if (node) parent.appendChild(node);
  }
}

function nodeOf(child: Exclude<Child, Child[] | (() => Child)>): Node | null {
  if (child === null || child === undefined || typeof child === 'boolean') return null;
  return child instanceof Node ? child : document.createTextNode(String(child));
}

function follow(end: Text, read: () => Child): void {
  let nodes: Node[] = [];
  effect(() => {
    const child = read();
    const [only] = nodes;
    if (nodes.length === 1 && only instanceof Text && (typeof child === 'string' || typeof child === 'number')) {
      const text = String(child);
      if (only.data !== text) only.data = text;
      return;
    }
    const next = untracked(() => nodesOf(child));
    place(end, nodes, next);
    nodes = next;
  });
  onEnd(() => nodes.forEach((node) => node.parentNode?.removeChild(node)));
}

export function nodesOf(child: Child): Node[] {
  const holder = document.createDocumentFragment();
  append(holder, child);
  return [...holder.childNodes];
}

export function place(end: Node, before: readonly Node[], after: readonly Node[]): void {
  const parent = end.parentNode;
  if (!parent) return;
  const staying = new Set(after);
  for (const node of before) if (!staying.has(node) && node.parentNode === parent) parent.removeChild(node);
  let next = end;
  for (let index = after.length - 1; index >= 0; index -= 1) {
    const node = after[index] as Node;
    if (node.nextSibling !== next || node.parentNode !== parent) parent.insertBefore(node, next);
    next = node;
  }
}
