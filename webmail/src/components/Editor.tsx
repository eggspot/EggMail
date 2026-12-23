import { useEffect, useRef } from 'preact/hooks';
import Squire from 'squire-rte';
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
  autoFocus?: boolean;
  onReady: (editor: EditorHandle) => void;
  onLeave?: () => void;
  onChange: () => void;
  addImage: (file: Blob, name: string) => AddedImage | null;
}

function imagesIn(files: DataTransferItemList | undefined): File[] {
  const items = [...(files ?? [])].filter((item) => item.kind === 'file' && item.type.startsWith('image/'));
  return items.map((item) => item.getAsFile()).filter((file) => file !== null);
}

export function Editor({ html, label, class: extra, autoFocus, onReady, onLeave, onChange, addImage }: EditorProps) {
  const root = useRef<HTMLDivElement>(null);
  const latest = useRef({ onReady, onLeave, onChange, addImage });
  latest.current = { onReady, onLeave, onChange, addImage };

  useEffect(() => {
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
        const image = latest.current.addImage(file, name);
        if (image) editor.insertImage(image.address, { 'data-cid': image.contentId, alt: name });
      };
      const adoptDataImages = () => {
        for (const image of element.querySelectorAll<HTMLImageElement>('img[src^="data:"]')) {
          const file = blobOfDataAddress(image.src);
          const added = file && latest.current.addImage(file, image.alt || 'image');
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
        latest.current.onChange();
      });
      latest.current.onReady({ squire: editor, root: element, insertImage, fragmentOf });
      const isTypingElsewhere = document.activeElement instanceof HTMLInputElement;
      if (autoFocus && !isTypingElsewhere) editor.focus().moveCursorToStart();
    });
    return () => {
      isStopped = true;
      latest.current.onLeave?.();
      squire?.destroy();
    };
  }, []);

  return (
    <div
      ref={root}
      class={extra}
      contentEditable
      role="textbox"
      aria-multiline="true"
      aria-label={label}
      spellcheck
    />
  );
}
