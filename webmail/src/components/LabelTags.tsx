import { Each } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { Label } from '../api/types';
import { observed } from '../lib/observable';
import { useApp } from '../state/app';

export function LabelTags({ mailboxId, keywords }: { mailboxId: Live<string>; keywords: Live<string[]> }) {
  const { labels } = useApp();
  const shown = observed(labels, () => {
    const known = keywords();
    return known.length ? labels.of(mailboxId()).filter((label) => known.includes(label.keyword)) : [];
  });
  return (
    <Each of={shown} by={(label) => label.id}>
      {(label) => <LabelTag label={label} />}
    </Each>
  );
}

export function LabelTag({ label }: { label: Live<Label> }) {
  return <span class={() => `tag color-${label().color}`}>{() => label().name}</span>;
}
