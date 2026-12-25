import type { Child } from 'eggmail-ui';
import { Observable } from '../lib/observable';

export interface Question {
  title: string;
  text: string;
  action: string;
  isDanger?: boolean;
}

export type DialogContent = (close: () => void) => Child;

interface OpenDialog {
  key: number;
  label: string;
  content: DialogContent;
  isWide: boolean;
  onClose: () => void;
}

export class Dialogs extends Observable {
  current: OpenDialog | null = null;
  question: (Question & { answer: (isYes: boolean) => void }) | null = null;
  private count = 0;

  show(label: string, content: DialogContent, onClose: () => void = () => undefined, isWide = false): void {
    this.close();
    this.current = { key: ++this.count, label, content, isWide, onClose };
    this.changed();
  }

  close(): void {
    const { current } = this;
    if (!current) return;
    this.current = null;
    this.changed();
    current.onClose();
  }

  confirm(question: Question): Promise<boolean> {
    this.question?.answer(false);
    return new Promise((resolve) => {
      const answer = (isYes: boolean) => {
        this.question = null;
        this.changed();
        resolve(isYes);
      };
      this.question = { ...question, answer };
      this.changed();
    });
  }
}
