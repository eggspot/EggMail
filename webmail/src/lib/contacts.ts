import type { CardBody } from '../api/types';

export const NO_CARD: CardBody = {
  name: '',
  givenName: null,
  familyName: null,
  nickname: null,
  organization: null,
  title: null,
  emails: [],
  phones: [],
  addresses: [],
  birthday: null,
  url: null,
  note: null,
};

export interface LetterGroup<T> {
  letter: string;
  people: T[];
}

const OTHERS = '#';

function letterOf(name: string): string {
  const plain = name.trim().normalize('NFD').replace(/\p{M}/gu, '').replace(/^đ/i, 'D').charAt(0).toUpperCase();
  return /\p{L}/u.test(plain) ? plain : OTHERS;
}

export function byLetter<T>(people: T[], nameOf: (person: T) => string): LetterGroup<T>[] {
  const groups = new Map<string, T[]>();
  for (const person of people) {
    const letter = letterOf(nameOf(person));
    groups.set(letter, [...(groups.get(letter) ?? []), person]);
  }
  const order = (letter: string) => (letter === OTHERS ? 1 : 0);
  return [...groups]
    .map(([letter, found]) => ({ letter, people: found.sort((a, b) => nameOf(a).localeCompare(nameOf(b))) }))
    .sort((a, b) => order(a.letter) - order(b.letter) || a.letter.localeCompare(b.letter));
}
