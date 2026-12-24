import { screen } from '@testing-library/dom';
import { show } from 'eggmail-ui/testing';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { MessageBody } from '../src/components/MessageBody';
import { en } from '../src/i18n/en';
import { useAsCleanRoom } from '../src/lib/cleanRoom';
import { AppContext, createApp } from '../src/state/app';
import { message } from './samples';

const TRACKED = message({ html: '<p>Hello</p><img src="https://tracker.example/a.gif?secret=1" width="80" height="80">' });

beforeEach(() => useAsCleanRoom(window));

afterEach(() => {
  useAsCleanRoom(null);
  window.localStorage.clear();
});

async function pageShown(origin: 'received' | 'own' | 'ai', prepare: (app: ReturnType<typeof createApp>) => void = () => undefined) {
  const app = createApp();
  prepare(app);
  show(() => {
    AppContext.provide(app);
    return <MessageBody mailboxId={() => 'm'} message={() => TRACKED} origin={origin} onCompose={() => undefined} />;
  });
  const frame = await screen.findByTitle(en.reader.frameTitle(TRACKED.from?.name ?? ''));
  return frame.getAttribute('src')?.split('/').at(-1);
}

const isAskedFirst = () => screen.queryByRole('button', { name: en.reader.showImages }) !== null;

describe('remote images', () => {
  it.each(['received', 'own', 'ai'] as const)('wait for the person in a message that is %s', async (origin) => {
    expect(await pageShown(origin)).toBe('message.html');
    expect(isAskedFirst()).toBe(true);
  });

  it.each(['received', 'own'] as const)('show at once in a message that is %s when the person always wants them', async (origin) => {
    expect(await pageShown(origin, ({ preferences }) => (preferences.images = 'always'))).toBe('message-with-images.html');
  });

  it('never load by themselves in what an AI wrote', async () => {
    expect(await pageShown('ai', ({ preferences }) => (preferences.images = 'always'))).toBe('message.html');
    expect(isAskedFirst()).toBe(true);
  });

  it('of a trusted sender still wait when they are quoted in an own message', async () => {
    const trust = ({ preferences }: ReturnType<typeof createApp>) => preferences.trust('thienthanh.example');
    expect(await pageShown('own', trust)).toBe('message.html');
  });
});
