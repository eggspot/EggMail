import { createContext } from 'preact';
import { useContext, useEffect, useRef } from 'preact/hooks';
import { LanguageChoice } from '../i18n';
import { Shortcuts } from '../lib/shortcuts';
import type { Command, Handlers } from '../lib/shortcuts';
import { Composing } from './composing';
import { Dialogs } from './dialogs';
import { FileImports } from './fileImports';
import { MailStore } from './mail';
import { Organizing } from './organizing';
import { Outbox } from './outbox';
import { Preferences } from './preferences';
import { Session } from './session';
import { Theme } from './theme';
import { Toasts } from './toasts';

export interface App {
  session: Session;
  store: MailStore;
  outbox: Outbox;
  composing: Composing;
  organizing: Organizing;
  fileImports: FileImports;
  toasts: Toasts;
  dialogs: Dialogs;
  shortcuts: Shortcuts;
  theme: Theme;
  preferences: Preferences;
  language: LanguageChoice;
}

export function createApp(): App {
  const language = new LanguageChoice();
  const store = new MailStore();
  const toasts = new Toasts();
  const dialogs = new Dialogs();
  const outbox = new Outbox(store);
  const composing = new Composing(store, outbox, toasts, dialogs, language);
  const fileImports = new FileImports();
  fileImports.onProgress = (mailboxId) => void store.sync(mailboxId);
  store.onReachable = () => {
    outbox.sendWaiting();
    composing.draft?.retrySaving();
  };
  return {
    session: new Session(),
    store,
    outbox,
    composing,
    organizing: new Organizing(store, toasts, dialogs, language),
    fileImports,
    toasts,
    dialogs,
    shortcuts: new Shortcuts(),
    theme: new Theme(),
    preferences: new Preferences(),
    language,
  };
}

export function hasUnsentWork({ composing, store, fileImports }: App): boolean {
  return composing.hasUnsentWork() || store.hasUnsentEdits() || fileImports.isSending;
}

export const AppContext = createContext<App | null>(null);

export function useApp(): App {
  const app = useContext(AppContext);
  if (!app) throw new Error('The app context is missing.');
  return app;
}

export function useShortcuts(handlers: Handlers, isOn = true): void {
  const { shortcuts } = useApp();
  const latest = useRef(handlers);
  latest.current = handlers;
  const commands = Object.keys(handlers).join();
  useEffect(() => {
    if (!isOn) return;
    const names = commands.split(',').filter(Boolean) as Command[];
    return shortcuts.add(Object.fromEntries(names.map((name) => [name, () => latest.current[name]?.()])));
  }, [shortcuts, commands, isOn]);
}
