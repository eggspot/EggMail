export interface MatchedPart {
  text: string;
  isMatch: boolean;
}

const OPERATOR = /^[a-z]+:/i;

export function plain(text: string): string {
  return text.normalize('NFD').replace(/\p{M}/gu, '').replace(/đ/g, 'd').replace(/Đ/g, 'D').toLowerCase();
}

export function searchedWords(query: string): string[] {
  const words = query.split(/[\s"]+/).filter((word) => word && !OPERATOR.test(word));
  return words.map((word) => plain(word).replace(/[^\p{L}\p{N}]/gu, '')).filter(Boolean);
}

export function matchedParts(text: string, words: string[]): MatchedPart[] {
  if (!words.length || !text) return [{ text, isMatch: false }];
  const parts: MatchedPart[] = [];
  const add = (piece: string, isMatch: boolean) => {
    const last = parts.at(-1);
    if (last && last.isMatch === isMatch) last.text += piece;
    else if (piece) parts.push({ text: piece, isMatch });
  };
  for (const piece of text.split(/([\p{L}\p{N}\p{M}]+)/u)) {
    const compared = plain(piece);
    const found = words.filter((word) => compared.startsWith(word)).sort((a, b) => b.length - a.length)[0];
    if (!found) {
      add(piece, false);
      continue;
    }
    const letters = piece.match(/\P{M}\p{M}*/gu) ?? [];
    add(letters.slice(0, found.length).join(''), true);
    add(letters.slice(found.length).join(''), false);
  }
  return parts;
}
