import { effect } from 'eggmail-ui';
import type { May } from 'eggmail-ui';
import { read } from 'eggmail-ui';

export function pageTitle(title: May<string>): void {
  effect(() => {
    const text = read(title);
    document.title = text ? `${text} - EggMail` : 'EggMail';
  });
}
