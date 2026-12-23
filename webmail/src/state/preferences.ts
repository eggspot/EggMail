import { Observable } from '../lib/observable';
import { remember, remembered } from '../lib/storage';

export type ImageRule = 'ask' | 'always';

const IMAGES = 'eggmail.images';
const TRUSTED = 'eggmail.trustedImageDomains';
const FIRST_MAILBOX = 'eggmail.firstMailbox';
const MOST_TRUSTED = 500;

export class Preferences extends Observable {
  get images(): ImageRule {
    return remembered(IMAGES) === 'always' ? 'always' : 'ask';
  }

  set images(rule: ImageRule) {
    remember(IMAGES, rule === 'ask' ? null : rule);
    this.changed();
  }

  get trustedDomains(): string[] {
    try {
      const stored: unknown = JSON.parse(remembered(TRUSTED) ?? '[]');
      return Array.isArray(stored) ? stored.filter((domain) => typeof domain === 'string') : [];
    } catch {
      return [];
    }
  }

  trust(domain: string): void {
    const domains = [...new Set([...this.trustedDomains, domain])].slice(-MOST_TRUSTED);
    remember(TRUSTED, JSON.stringify(domains));
    this.changed();
  }

  stopTrusting(domain: string): void {
    const domains = this.trustedDomains.filter((other) => other !== domain);
    remember(TRUSTED, domains.length ? JSON.stringify(domains) : null);
    this.changed();
  }

  showsImagesOf(domain: string): boolean {
    return this.images === 'always' || this.trustedDomains.includes(domain);
  }

  get firstMailbox(): string | null {
    return remembered(FIRST_MAILBOX);
  }

  set firstMailbox(id: string | null) {
    remember(FIRST_MAILBOX, id);
    this.changed();
  }
}
