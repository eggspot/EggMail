import type { ComponentChildren } from 'preact';
import { Icon } from './Icon';
import type { IconName } from './Icon';

export function Placeholder({ icon, title, text, children }: {
  icon: IconName;
  title: string;
  text?: string;
  children?: ComponentChildren;
}) {
  return (
    <div class="placeholder">
      <span class="placeholder-art">
        <Icon name={icon} size="xl" />
      </span>
      <h3>{title}</h3>
      {text && <p>{text}</p>}
      {children}
    </div>
  );
}

const WIDTHS = [
  [45, 80, 95],
  [30, 60, 80],
  [60, 95, 80],
  [30, 80, 60],
  [45, 60, 95],
  [60, 80, 45],
  [30, 95, 80],
  [45, 60, 80],
];

export function LoadingRows({ label, count = WIDTHS.length }: { label: string; count?: number }) {
  return (
    <div class="thread-list" aria-busy="true" aria-label={label}>
      {WIDTHS.slice(0, count).map((widths, index) => (
        <div class="sk-row" key={index}>
          <span class="sk sk-circle" />
          <span class="sk-lines">
            {widths.map((width) => (
              <span class={`sk sk-w${width}`} key={width} />
            ))}
          </span>
        </div>
      ))}
    </div>
  );
}

export function LoadingLines() {
  return (
    <div class="sk-lines loading-lines" aria-busy="true">
      <span class="sk sk-w80" />
      <span class="sk sk-w95" />
      <span class="sk sk-w60" />
    </div>
  );
}
