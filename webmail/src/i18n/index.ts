import { useContext, useMemo } from 'preact/hooks';
import { createContext } from 'preact';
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
    document.documentElement.lang = this.language;
  }

  get texts(): Texts {
    return LANGUAGES[this.language];
  }

  choose(language: Language): void {
    this.language = language;
    document.documentElement.lang = language;
    remember(KEY, language);
    this.changed();
  }
}

export const LanguageContext = createContext<Language>('en');

export function useText(): Texts {
  return LANGUAGES[useContext(LanguageContext)];
}

export function useFormats(): Formats {
  const texts = useText();
  return useMemo(() => formatsOf(texts), [texts]);
}
