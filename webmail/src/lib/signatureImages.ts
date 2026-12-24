const LARGEST_CHARS = 40_000;
const WIDTHS = [480, 320, 240, 160, 96];
const KEPT_TYPES = new Set(['image/png', 'image/jpeg', 'image/gif']);
const JPEG_QUALITY = 0.82;

function dataAddressOf(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.addEventListener('load', () => resolve(String(reader.result)));
    reader.addEventListener('error', () => reject(reader.error ?? new Error('The image could not be read.')));
    reader.readAsDataURL(file);
  });
}

function drawn(image: ImageBitmap, width: number): HTMLCanvasElement {
  const canvas = document.createElement('canvas');
  const scale = Math.min(1, width / image.width);
  canvas.width = Math.max(1, Math.round(image.width * scale));
  canvas.height = Math.max(1, Math.round(image.height * scale));
  canvas.getContext('2d')?.drawImage(image, 0, 0, canvas.width, canvas.height);
  return canvas;
}

function onWhite(canvas: HTMLCanvasElement): HTMLCanvasElement {
  const context = canvas.getContext('2d');
  if (!context) return canvas;
  context.globalCompositeOperation = 'destination-over';
  context.fillStyle = '#ffffff';
  context.fillRect(0, 0, canvas.width, canvas.height);
  return canvas;
}

export async function signatureImage(file: Blob): Promise<string> {
  if (KEPT_TYPES.has(file.type)) {
    const address = await dataAddressOf(file);
    if (address.length <= LARGEST_CHARS) return address;
  }
  const image = await createImageBitmap(file);
  try {
    let smallest = '';
    for (const width of WIDTHS) {
      const canvas = drawn(image, width);
      const sharp = canvas.toDataURL('image/png');
      if (sharp.length <= LARGEST_CHARS) return sharp;
      smallest = onWhite(canvas).toDataURL('image/jpeg', JPEG_QUALITY);
      if (smallest.length <= LARGEST_CHARS) return smallest;
    }
    return smallest;
  } finally {
    image.close();
  }
}
