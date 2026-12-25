import { createElement } from './elements';
import type { Child, Component, Ref } from './elements';
import { untracked } from './state';

type Attribute<T> = T | null | undefined | (() => T | null | undefined);
type Flag = boolean | 'true' | 'false';
type On<E extends Event, T extends Element> = (event: E & { currentTarget: T }) => void;

interface Events<T extends Element> {
  onBlur?: On<FocusEvent, T>;
  onCancel?: On<Event, T>;
  onChange?: On<Event, T>;
  onClick?: On<MouseEvent, T>;
  onContextMenu?: On<PointerEvent, T>;
  onDblClick?: On<MouseEvent, T>;
  onDragLeave?: On<DragEvent, T>;
  onDragOver?: On<DragEvent, T>;
  onDrop?: On<DragEvent, T>;
  onFocus?: On<FocusEvent, T>;
  onInput?: On<InputEvent, T>;
  onKeyDown?: On<KeyboardEvent, T>;
  onLoad?: On<Event, T>;
  onMouseDown?: On<MouseEvent, T>;
  onPaste?: On<ClipboardEvent, T>;
  onPointerCancel?: On<PointerEvent, T>;
  onPointerDown?: On<PointerEvent, T>;
  onPointerMove?: On<PointerEvent, T>;
  onPointerUp?: On<PointerEvent, T>;
  onScroll?: On<Event, T>;
  onSubmit?: On<SubmitEvent, T>;
  onToggle?: On<Event, T>;
}

type StateAttributes = {
  [name in `aria-${string}`]?: Attribute<string | number | Flag>;
} & {
  [name in `data-${string}`]?: Attribute<string | number | Flag>;
};

export interface CommonAttributes<T extends Element> extends Events<T> {
  children?: Child;
  ref?: Ref<T>;
  class?: Attribute<string>;
  id?: Attribute<string>;
  title?: Attribute<string>;
  role?: Attribute<string>;
  lang?: Attribute<string>;
  dir?: Attribute<string>;
  hidden?: Attribute<boolean>;
  inert?: Attribute<boolean>;
  popover?: Attribute<'auto' | 'manual'>;
  tabIndex?: Attribute<number>;
  spellcheck?: Attribute<Flag>;
  contentEditable?: Attribute<Flag>;
}

export interface FormAttributes {
  accept?: Attribute<string>;
  autocapitalize?: Attribute<string>;
  autocomplete?: Attribute<string>;
  autofocus?: Attribute<boolean>;
  checked?: Attribute<boolean>;
  disabled?: Attribute<boolean>;
  enterkeyhint?: Attribute<string>;
  for?: Attribute<string>;
  inputMode?: Attribute<string>;
  label?: Attribute<string>;
  list?: Attribute<string>;
  max?: Attribute<number | string>;
  maxLength?: Attribute<number>;
  min?: Attribute<number | string>;
  minLength?: Attribute<number>;
  multiple?: Attribute<boolean>;
  name?: Attribute<string>;
  noValidate?: Attribute<boolean>;
  pattern?: Attribute<string>;
  placeholder?: Attribute<string>;
  readOnly?: Attribute<boolean>;
  required?: Attribute<boolean>;
  rows?: Attribute<number>;
  selected?: Attribute<boolean>;
  size?: Attribute<number>;
  step?: Attribute<number | string>;
  type?: Attribute<string>;
  value?: Attribute<string | number>;
}

export interface OtherAttributes {
  alt?: Attribute<string>;
  colSpan?: Attribute<number>;
  dateTime?: Attribute<string>;
  download?: Attribute<string | boolean>;
  height?: Attribute<number | string>;
  high?: Attribute<number>;
  href?: Attribute<string>;
  low?: Attribute<number>;
  open?: Attribute<boolean>;
  optimum?: Attribute<number>;
  referrerpolicy?: Attribute<string>;
  rel?: Attribute<string>;
  rowSpan?: Attribute<number>;
  sandbox?: Attribute<string>;
  scope?: Attribute<string>;
  src?: Attribute<string>;
  srcdoc?: Attribute<string>;
  target?: Attribute<string>;
  width?: Attribute<number | string>;
}

export type HtmlAttributes<T extends HTMLElement> = CommonAttributes<T> & FormAttributes & OtherAttributes & StateAttributes;

type SvgAttributes<T extends SVGElement> = CommonAttributes<T> &
  StateAttributes & {
    [name in
      | 'cx' | 'cy' | 'd' | 'fill' | 'focusable' | 'height' | 'href' | 'points' | 'preserveAspectRatio' | 'r' | 'rx' | 'stroke'
      | 'text-anchor' | 'transform' | 'viewBox' | 'width' | 'x' | 'x1' | 'x2' | 'y' | 'y1' | 'y2']?: Attribute<string | number>;
  };

type SvgNames = 'svg' | 'g' | 'use' | 'path' | 'rect' | 'line' | 'circle' | 'polyline' | 'polygon' | 'text' | 'tspan';

export namespace JSX {
  export type Element = Child;
  export type ElementType = string | Component<never>;
  export interface ElementChildrenAttribute {
    children: unknown;
  }
  export type IntrinsicElements = {
    [name in keyof HTMLElementTagNameMap]: HtmlAttributes<HTMLElementTagNameMap[name]>;
  } & {
    [name in SvgNames]: SvgAttributes<SVGElementTagNameMap[name]>;
  };
}

export function Fragment({ children }: { children?: Child }): Child {
  return children;
}

export function jsx(type: string | Component<never>, properties: Record<string, unknown>): Child {
  if (typeof type === 'string') return createElement(type, properties);
  return untracked(() => (type as Component<Record<string, unknown>>)(properties));
}

export const jsxs = jsx;
export const jsxDEV = jsx;
