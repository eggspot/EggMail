export interface Surroundings {
  isEmbedded: boolean;
  frame: HTMLElement;
  root: Document | ShadowRoot;
  width: () => number;
}

const wholePage: Surroundings = {
  isEmbedded: false,
  frame: document.documentElement,
  root: document,
  width: () => window.innerWidth,
};

let current = wholePage;

export const surroundings = (): Surroundings => current;

export function embedIn(frame: HTMLElement, root: ShadowRoot): () => void {
  current = { isEmbedded: true, frame, root, width: () => frame.clientWidth };
  return () => {
    current = wholePage;
  };
}

export function focused(): Element | null {
  return current.root.activeElement;
}
