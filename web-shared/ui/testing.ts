import type { Child } from './elements';
import { mount } from './flow';

const mounted = new Set<() => void>();

export function show(build: () => Child): HTMLElement {
  const place = document.body.appendChild(document.createElement('div'));
  const end = mount(place, build);
  mounted.add(() => {
    end();
    place.remove();
  });
  return place;
}

export function clearPage(): void {
  for (const end of mounted) end();
  mounted.clear();
}
