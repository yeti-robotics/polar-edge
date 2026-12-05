// Draws the placeholder app icon: a faceted ice crystal (the Flash Freeze
// product mark) on Dark Prussian Blue. It is a stand-in until the white YETI
// mascot is supplied in assets/brand/ (see SPEC.md section 12.4). Writes a
// 1024 px PNG with no dependencies; `pnpm tauri icon` makes the other sizes.
import { writeFileSync, mkdirSync } from "node:fs";
import { deflateSync } from "node:zlib";

const S = 1024;
const hex = (h) => [parseInt(h.slice(1, 3), 16), parseInt(h.slice(3, 5), 16), parseInt(h.slice(5, 7), 16)];
const prussian = hex("#164664");
const ice = hex("#8ACCEF");
const yeti = hex("#54B6E5");
const cyan = hex("#2599D2");

// Crystal: a tall hexagon split into facets.
const cx = S / 2, cy = S / 2;
const top = [cx, cy - 330], bottom = [cx, cy + 330];
const ul = [cx - 220, cy - 120], ur = [cx + 220, cy - 120];
const ll = [cx - 220, cy + 120], lr = [cx + 220, cy + 120];
const mid = [cx, cy + 10];
const facets = [
  { pts: [top, ur, mid], c: ice },
  { pts: [top, mid, ul], c: yeti },
  { pts: [ul, mid, ll], c: cyan },
  { pts: [ur, lr, mid], c: yeti },
  { pts: [ll, mid, bottom], c: yeti },
  { pts: [mid, lr, bottom], c: ice },
];

function inTri(p, [a, b, c]) {
  const s = (p1, p2, p3) => (p1[0] - p3[0]) * (p2[1] - p3[1]) - (p2[0] - p3[0]) * (p1[1] - p3[1]);
  const d1 = s(p, a, b), d2 = s(p, b, c), d3 = s(p, c, a);
  const neg = d1 < 0 || d2 < 0 || d3 < 0, pos = d1 > 0 || d2 > 0 || d3 > 0;
  return !(neg && pos);
}

// Rounded-square tile with one chamfered corner (the app's signature shape).
const radius = 180, chamfer = 200;
function inRounded(x, y) {
  const r = radius;
  const qx = x < r ? r - x : x > S - r ? x - (S - r) : 0;
  const qy = y < r ? r - y : y > S - r ? y - (S - r) : 0;
  if (qx * qx + qy * qy > r * r) return false;
  // Chamfer the top-right corner.
  return (S - x) + y >= chamfer + 40;
}

const raw = Buffer.alloc((S * 4 + 1) * S);
for (let y = 0; y < S; y++) {
  raw[y * (S * 4 + 1)] = 0;
  for (let x = 0; x < S; x++) {
    const o = y * (S * 4 + 1) + 1 + x * 4;
    let rgba = [0, 0, 0, 0];
    if (inRounded(x + 0.5, y + 0.5)) {
      rgba = [...prussian, 255];
      for (const f of facets) if (inTri([x + 0.5, y + 0.5], f.pts)) rgba = [...f.c, 255];
    }
    raw.set(rgba, o);
  }
}

function crc32(buf) {
  let c, crc = 0xffffffff;
  for (let n = 0; n < buf.length; n++) {
    c = (crc ^ buf[n]) & 0xff;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    crc = (crc >>> 8) ^ c;
  }
  return (crc ^ 0xffffffff) >>> 0;
}
function chunk(type, data) {
  const len = Buffer.alloc(4); len.writeUInt32BE(data.length);
  const td = Buffer.concat([Buffer.from(type), data]);
  const crc = Buffer.alloc(4); crc.writeUInt32BE(crc32(td));
  return Buffer.concat([len, td, crc]);
}
const ihdr = Buffer.alloc(13);
ihdr.writeUInt32BE(S, 0); ihdr.writeUInt32BE(S, 4);
ihdr[8] = 8; ihdr[9] = 6; ihdr[10] = 0; ihdr[11] = 0; ihdr[12] = 0;
const png = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  chunk("IHDR", ihdr),
  chunk("IDAT", deflateSync(raw, { level: 9 })),
  chunk("IEND", Buffer.alloc(0)),
]);
mkdirSync("src-tauri/icons", { recursive: true });
writeFileSync("src-tauri/icons/source.png", png);
console.log("wrote src-tauri/icons/source.png");
