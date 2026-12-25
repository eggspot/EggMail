import { createContext, effect, onEnd } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../api/mail';
import type { HeldMail, Label, MailTimer, MessageSummary, Template } from '../api/types';
import { LanguageChoice } from '../i18n';
import { Shortcuts } from '../lib/shortcuts';
import type { Handlers } from '../lib/shortcuts';
import { Composing } from './composing';
import { Dialogs } from './dialogs';
import { FileImports } from './fileImports';
import { MailStore } from './mail';
import { MailboxLists } from './mailboxLists';
import { Organizing } from './organizing';
import { Outbox } from './outbox';
import { Personal } from './personal';
import { Preferences } from './preferences';
import { Session } from './session';
import type { Visitor } from './session';
import { Theme } from './theme';
import { Toasts } from './toasts';

export interface App {
  session: Session;
  store: MailStore;
  outbox: Outbox;
  composing: Composing;
  organizing: Organizing;
  personal: Personal;
  labels: MailboxLists<Label>;
  timers: MailboxLists<MailTimer>;
  templates: MailboxLists<Template>;
  held: MailboxLists<HeldMail>;
  fileImports: FileImports;
  toasts: Toasts;
  dialogs: Dialogs;
  shortcuts: Shortcuts;
  theme: Theme;
  preferences: Preferences;
  language: LanguageChoice;
  productActions: ProductAction[];
}

export interface ProductAction {
  id: string;
  title: string;
  isShown?: (message: MessageSummary) => boolean;
  run: (mailboxId: string, message: MessageSummary) => void;
}

export interface Embedding {
  visitor: Visitor;
  actions: ProductAction[];
}

export function createApp(embedding?: Embedding): App {
  const language = new LanguageChoice();
  const store = new MailStore();
  const toasts = new Toasts();
  const dialogs = new Dialogs();
  const personal = new Personal();
  const labels = new MailboxLists(mail.labels);
  const timers = new MailboxLists(mail.timers);
  const outbox = new Outbox(store, personal);
  const composing = new Composing({ store, outbox, timers, toasts, dialogs, language });
  const fileImports = new FileImports();
  fileImports.onProgress = (mailboxId) => void store.sync(mailboxId);
  store.onSynced = (mailboxId) => void timers.refresh(mailboxId);
  store.onReachable = () => {
    outbox.sendWaiting();
    composing.draft?.retrySaving();
  };
  return {
    session: new Session(embedding?.visitor),
    store,
    outbox,
    composing,
    organizing: new Organizing({ store, labels, timers, toasts, dialogs, language }),
    personal,
    labels,
    timers,
    templates: new MailboxLists(mail.templates),
    held: new MailboxLists(mail.quarantine),
    fileImports,
    toasts,
    dialogs,
    shortcuts: new Shortcuts(),
    theme: new Theme(),
    preferences: new Preferences(),
    language,
    productActions: embedding?.actions ?? [],
  };
}

export function hasUnsentWork({ composing, store, fileImports }: App): boolean {
  return composing.hasUnsentWork() || store.hasUnsentEdits() || fileImports.isSending;
}

export const AppContext = createContext<App>('The app');
export const useApp = AppContext.use;

export function useShortcuts(handlers: Handlers, isOn: Live<boolean> = () => true): void {
  const { shortcuts } = useApp();
  effect(() => {
    if (isOn()) onEnd(shortcuts.add(handlers));
  });
}
