import { createRef, onEnd } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import Squire from 'squire-rte';
import { surroundings } from '../../../web-shared/surroundings';
import { cleanRoom } from '../lib/cleanRoom';
import { textOfHtml } from '../lib/htmlText';
import { blobOfDataAddress } from '../lib/inlineImages';
import { editableFragment } from '../lib/sanitize';

export interface AddedImage {
  address: string;
  contentId: string;
}

export interface EditorHandle {
  squire: Squire;
  root: HTMLElement;
  insertImage: (file: Blob, name: string) => void;
  fragmentOf: (html: string) => DocumentFragment;
}

interface EditorProps {
  html: string;
  label: string;
  class?: string;
  isFocused?: boolean;
  onReady: (editor: EditorHandle) => void;
  onLeave?: () => void;
  onChange: () => void;
  addImage: (file: Blob, name: string) => AddedImage | null;
}

function imagesIn(files: DataTransferItemList | undefined): File[] {
  const items = [...(files ?? [])].filter((item) => item.kind === 'file' && item.type.startsWith('image/'));
  return items.map((item) => item.getAsFile()).filter((file) => file !== null);
}

const SLOT = 'eggmail-editor';
let editors = 0;

function outsideShadow(element: HTMLElement): Child {
  editors += 1;
  const name = `${SLOT}-${editors}`;
  element.slot = name;
  element.dataset.eggmailEditor = '';
  surroundings().frame.append(element);
  onEnd(() => element.remove());
  return <slot name={name} />;
}

export function Editor({ html, label, class: extra, isFocused, onReady, onLeave, onChange, addImage }: EditorProps) {
  const root = createRef<HTMLDivElement>();
  const page = (
    <div
      ref={root}
      class={extra}
      contentEditable="true"
      role="textbox"
      aria-multiline="true"
      aria-label={label}
      spellcheck="true"
    />
  );
  let isStopped = false;
  let squire: Squire | null = null;
  void cleanRoom().then((room) => {
    const element = root.current;
    if (isStopped || !element) return;
    const fragmentOf = (text: string) => editableFragment(text, room);
    const editor = new Squire(element, {
      blockTag: 'DIV',
      sanitizeToDOMFragment: fragmentOf,
      toPlainText: textOfHtml,
      addLinks: true,
    });
    squire = editor;
    editor._imageResizer?.destroy();
    const insertImage = (file: Blob, name: string) => {
      const image = addImage(file, name);
      if (image) editor.insertImage(image.address, { 'data-cid': image.contentId, alt: name });
    };
    const adoptDataImages = () => {
      for (const image of element.querySelectorAll<HTMLImageElement>('img[src^="data:"]')) {
        const file = blobOfDataAddress(image.src);
        const added = file && addImage(file, image.alt || 'image');
        if (!added) {
          image.remove();
          continue;
        }
        image.src = added.address;
        image.dataset.cid = added.contentId;
      }
    };
    editor.setHTML(html);
    editor.addEventListener('pasteImage', (event) => {
      const { clipboardData } = (event as CustomEvent<{ clipboardData?: DataTransfer }>).detail;
      for (const file of imagesIn(clipboardData?.items)) insertImage(file, file.name || 'image.png');
    });
    editor.addEventListener('input', () => {
      adoptDataImages();
      onChange();
    });
    onReady({ squire: editor, root: element, insertImage, fragmentOf });
    const isTypingElsewhere = document.activeElement instanceof HTMLInputElement;
    if (isFocused && !isTypingElsewhere) editor.focus().moveCursorToStart();
  });
  onEnd(() => {
    isStopped = true;
    onLeave?.();
    squire?.destroy();
  });
  return surroundings().isEmbedded && root.current ? outsideShadow(root.current) : page;
}
