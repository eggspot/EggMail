const EMPTY_PAGE = `${import.meta.env.BASE_URL}frames/message.html`;

let room: Promise<Window> | null = null;

function openRoom(): Promise<Window> {
  return new Promise((resolve, reject) => {
    const frame = document.createElement('iframe');
    frame.hidden = true;
    frame.title = '';
    frame.setAttribute('sandbox', 'allow-same-origin');
    frame.addEventListener('load', () => {
      const opened = frame.contentDocument?.defaultView;
      if (opened) resolve(opened);
      else reject(new Error('The room for cleaning mail did not open.'));
    });
    frame.src = EMPTY_PAGE;
    document.body.append(frame);
  });
}

export function cleanRoom(): Promise<Window> {
  room ??= openRoom().catch((error: unknown) => {
    room = null;
    throw error;
  });
  return room;
}

export function useAsCleanRoom(opened: Window | null): void {
  room = opened && Promise.resolve(opened);
}
