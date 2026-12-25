import { qrCodePath } from '../../../web-shared/qrCode';

export function QrCode({ text, label }: { text: string; label: string }) {
  const drawn = qrCodePath(text);
  if (!drawn) return null;
  return (
    <svg class="qr-code" viewBox={`0 0 ${drawn.size} ${drawn.size}`} role="img" aria-label={label} shape-rendering="crispEdges">
      <rect class="qr-ground" width={drawn.size} height={drawn.size} />
      <path class="qr-cells" d={drawn.path} />
    </svg>
  );
}
