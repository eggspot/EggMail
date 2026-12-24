import type { ComponentChildren } from 'preact';

interface CardProps {
  title: string;
  text?: ComponentChildren;
  lead?: ComponentChildren;
  end?: ComponentChildren;
  foot?: ComponentChildren;
  children?: ComponentChildren;
}

export function Card({ title, text, lead, end, foot, children }: CardProps) {
  return (
    <section class="card">
      <div class="card-head">
        {lead}
        <div class="card-head-text">
          <h2>{title}</h2>
          {text && <p>{text}</p>}
        </div>
        {end}
      </div>
      {children}
      {foot && <div class="card-foot">{foot}</div>}
    </section>
  );
}
