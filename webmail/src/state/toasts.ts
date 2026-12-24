import { Observable } from '../lib/observable';

const SHOWN_MS = 6_000;

export interface Toast {
  id: number;
  text: string;
  action?: { label: string; run: () => void };
}

export class Toasts extends Observable {
  current: Toast | null = null;
  private count = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;

  show(text: string, action?: Toast['action'], shownMs = SHOWN_MS): number {
    clearTimeout(this.timer);
    const id = ++this.count;
    this.current = { id, text, action };
    this.timer = setTimeout(() => this.dismiss(id), shownMs);
    this.changed();
    return id;
  }

  dismiss(id?: number): void {
    if (!this.current || (id !== undefined && this.current.id !== id)) return;
    clearTimeout(this.timer);
    this.current = null;
    this.changed();
  }

  runAction(): void {
    const action = this.current?.action;
    this.dismiss();
    action?.run();
  }
}
