import { fireEvent } from '@testing-library/dom';
import { show } from 'eggmail-ui/testing';
import { describe, expect, it, vi } from 'vitest';
import { MessageFrame } from '../src/components/MessageFrame';
import { cleanMailIn } from '../src/lib/sanitize';
import { AppContext, createApp } from '../src/state/app';

const BASE = import.meta.env.BASE_URL;

function frameOf(html: string, change: { showsRemoteImages?: boolean; hasOwnColors?: boolean } = {}) {
  const onCompose = vi.fn();
  const container = show(() => {
    AppContext.provide(createApp());
    return (
      <MessageFrame
        html={() => html}
        title="Message from Minh"
        hasOwnColors={() => change.hasOwnColors ?? false}
        showsRemoteImages={change.showsRemoteImages ?? false}
        imageAddresses={() => new Map([['logo', 'blob:logo']])}
        onCompose={onCompose}
      />
    );
  });
  const frame = container.querySelector('iframe') as HTMLIFrameElement;
  const page = frame.contentDocument as Document;
  page.open();
  page.write('<!doctype html><html><head></head><body></body></html>');
  page.close();
  fireEvent.load(frame);
  return { frame, page, onCompose };
}

describe('the frame of a message', () => {
  it('can run no script, send no form and take over no page', () => {
    const { frame } = frameOf('<p>Hello</p>');
    const rights = frame.getAttribute('sandbox')?.split(' ') ?? [];
    expect(rights.sort()).toEqual(['allow-popups', 'allow-popups-to-escape-sandbox', 'allow-same-origin']);
    expect(frame.hasAttribute('srcdoc')).toBe(false);
  });

  it('uses the page whose policy loads nothing from outside until the reader asks for images', () => {
    expect(frameOf('<p>Hello</p>').frame.getAttribute('src')).toBe(`${BASE}frames/message.html`);
    expect(frameOf('<p>Hello</p>', { showsRemoteImages: true }).frame.getAttribute('src')).toBe(`${BASE}frames/message-with-images.html`);
  });

  it('shows the message and its own images', () => {
    const { page } = frameOf('<div><p>Hello</p><img data-cid="logo"></div>');
    expect(page.body.textContent).toBe('Hello');
    expect(page.querySelector('img')?.getAttribute('src')).toBe('blob:logo');
  });

  it('opens the composer for mail addresses', () => {
    const { html } = cleanMailIn(window, '<a href="mailto:lan@example.com">Lan</a>', { allowRemoteImages: false, blockedLabel: String });
    const { page, onCompose } = frameOf(html);
    fireEvent.click(page.querySelector('a') as Element);
    expect(onCompose).toHaveBeenCalledWith('mailto:lan@example.com');
  });

  it('gives the page of a message with its own colors a light scheme', () => {
    const { page } = frameOf('<div>Hello</div>', { hasOwnColors: true });
    expect(page.querySelector('style[data-theme]')?.textContent).toContain('color-scheme: light');
  });
});
