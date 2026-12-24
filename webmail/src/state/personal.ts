import { kept } from 'eggmail-ui';
import { mail, personal } from '../api/mail';
import type { CompanyRules, HeldMail, PersonPreferences } from '../api/types';
import { Observable } from '../lib/observable';

const STANDARD: PersonPreferences = { undoSeconds: 5, notifies: 'inbox', readReceipts: 'ask', weekStartsOn: 'monday' };
const STANDARD_COMPANY: CompanyRules = { name: '', forwarding: 'anywhere', allowsAppPasswords: true, peopleReleaseMail: true };

export class Personal extends Observable {
  preferences = STANDARD;
  company = STANDARD_COMPANY;
  waitingForGroups: HeldMail[] = [];

  private take({ company, ...preferences }: PersonPreferences & { company: CompanyRules }): void {
    this.preferences = kept(this.preferences, preferences);
    this.company = kept(this.company, company);
    this.changed();
  }

  async load(): Promise<void> {
    this.take(await personal.preferences());
  }

  async change(change: Partial<PersonPreferences>): Promise<void> {
    this.take(await personal.changePreferences(change));
  }

  async refreshWaiting(): Promise<void> {
    const waiting = await mail.waitingForGroups().catch(() => null);
    if (!waiting) return;
    this.waitingForGroups = kept(this.waitingForGroups, waiting);
    this.changed();
  }
}
