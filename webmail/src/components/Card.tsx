import type { Child } from 'eggmail-ui';

interface CardProps {
  title: Child;
  text?: Child;
  lead?: Child;
  end?: Child;
  foot?: Child;
  children?: Child;
}

function introOf(text: Child): Child {
  if (typeof text === 'function') return () => introOf(text());
  return text && <p>{text}</p>;
}

export function Card({ title, text, lead, end, foot, children }: CardProps) {
  return (
    <section class="card">
      <div class="card-head">
        {lead}
        <div class="card-head-text">
          <h2>{title}</h2>
          {introOf(text)}
        </div>
        {end}
      </div>
      {children}
      {foot && <div class="card-foot">{foot}</div>}
    </section>
  );
}
