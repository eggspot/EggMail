import type { Child, Live } from 'eggmail-ui';
import { matchedParts } from '../lib/matches';

export function Highlighted({ text, words }: { text: Live<string>; words: Live<string[]> }): Child {
  return () => {
    if (!words().length) return text();
    return matchedParts(text(), words()).map((part) => (part.isMatch ? <mark>{part.text}</mark> : part.text));
  };
}
