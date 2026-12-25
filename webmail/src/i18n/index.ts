import { createContext } from 'eggmail-ui';
import { surroundings } from '../../../web-shared/surroundings';
import { Observable } from '../lib/observable';
import { remember, remembered } from '../lib/storage';
import { en } from './en';
import type { Texts } from './en';
import { formatsOf } from './formats';
import type { Formats } from './formats';
import { vi } from './vi';

export type { Texts } from './en';
export type Language = 'en' | 'vi';

export const LANGUAGES: Record<Language, Texts> = { en, vi };

const KEY = 'eggmail.language';

export function preferredLanguage(): Language {
  const stored = remembered(KEY);
  if (stored === 'en' || stored === 'vi') return stored;
  const wanted = navigator.languages.map((tag) => tag.slice(0, 2)).find((tag) => tag === 'en' || tag === 'vi');
  return wanted === 'vi' ? 'vi' : 'en';
}

export class LanguageChoice extends Observable {
  language = preferredLanguage();

  constructor() {
    super();
    surroundings().frame.lang = this.language;
  }

  get texts(): Texts {
    return LANGUAGES[this.language];
  }

  choose(language: Language): void {
    this.language = language;
    surroundings().frame.lang = language;
    remember(KEY, language);
    this.changed();
  }
}

export const LanguageContext = createContext<Language>('The language', 'en');

export function useText(): Texts {
  return LANGUAGES[LanguageContext.use()];
}

const formats = new Map<Texts, Formats>();

export function useFormats(): Formats {
  const texts = useText();
  const known = formats.get(texts) ?? formatsOf(texts);
  formats.set(texts, known);
  return known;
}
