import { surroundings } from '../../../web-shared/surroundings';
import { Observable } from '../lib/observable';
import { remember, remembered } from '../lib/storage';

export type ThemeChoice = 'system' | 'light' | 'dark';

const KEY = 'eggmail.theme';

export class Theme extends Observable {
  choice: ThemeChoice;
  round = 0;
  private readonly dark = window.matchMedia?.('(prefers-color-scheme: dark)');

  constructor() {
    super();
    const stored = remembered(KEY);
    this.choice = stored === 'light' || stored === 'dark' ? stored : 'system';
    this.apply();
    this.dark?.addEventListener('change', () => this.redraw());
  }

  choose(choice: ThemeChoice): void {
    this.choice = choice;
    remember(KEY, choice === 'system' ? null : choice);
    this.apply();
    this.redraw();
  }

  private apply(): void {
    if (this.choice === 'system') surroundings().frame.removeAttribute('data-theme');
    else surroundings().frame.setAttribute('data-theme', this.choice);
  }

  private redraw(): void {
    this.round += 1;
    this.changed();
  }
}
