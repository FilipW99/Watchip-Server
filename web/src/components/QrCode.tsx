// A QR code drawn as SVG, dark on white with the quiet zone scanners need.

import { encode } from 'uqr';

export function QrCode({ text, label }: { text: string; label: string }) {
  const { size, data } = encode(text, { ecc: 'M', border: 0 });
  const quiet = 4;
  let path = '';
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if (data[y][x]) path += `M${x + quiet} ${y + quiet}h1v1h-1z`;
    }
  }
  const total = size + quiet * 2;
  return (
    <svg class="qr-code" viewBox={`0 0 ${total} ${total}`} role="img" aria-label={label} shape-rendering="crispEdges">
      <rect width={total} height={total} fill="#fff" />
      <path d={path} fill="#000" />
    </svg>
  );
}
