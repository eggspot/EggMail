import { effect } from 'eggmail-ui';
import { surroundings } from '../../../web-shared/surroundings';
import type { May } from 'eggmail-ui';
import { read } from 'eggmail-ui';

export function pageTitle(title: May<string>): void {
  effect(() => {
    const text = read(title);
    if (surroundings().isEmbedded) return;
    document.title = text ? `${text} - EggMail` : 'EggMail';
  });
}
