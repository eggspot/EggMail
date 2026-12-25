import { openStream } from './client';

type Listener = (event: MessageEvent<string>) => void;

export class TokenEventSource {
  private readonly stop = new AbortController();
  private readonly listeners = new Map<string, Listener[]>();

  constructor(address: string) {
    void this.read(address);
  }

  addEventListener(name: string, listener: Listener): void {
    this.listeners.set(name, [...(this.listeners.get(name) ?? []), listener]);
  }

  close(): void {
    this.stop.abort();
  }

  private tell(name: string, data = ''): void {
    if (this.stop.signal.aborted) return;
    const event = new MessageEvent<string>(name, { data });
    for (const listener of this.listeners.get(name) ?? []) listener(event);
  }

  private async read(address: string): Promise<void> {
    try {
      const reader = (await openStream(address, this.stop.signal)).pipeThrough(new TextDecoderStream()).getReader();
      this.tell('open');
      let waiting = '';
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        const parts = (waiting + value).replaceAll('\r\n', '\n').split('\n\n');
        waiting = parts.pop() ?? '';
        for (const part of parts) this.announce(part);
      }
    } catch {
      this.tell('error');
      return;
    }
    this.tell('error');
  }

  private announce(part: string): void {
    let name = 'message';
    const data: string[] = [];
    for (const line of part.split('\n')) {
      if (line.startsWith('event:')) name = line.slice(6).trim();
      if (line.startsWith('data:')) data.push(line.slice(5).trimStart());
    }
    if (data.length) this.tell(name, data.join('\n'));
  }
}
