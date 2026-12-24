// Convertit les SVG Lucide (trait 24x24) en StreamGeometry Avalonia : une cle Icon.<nom> par icone.
// Usage : telecharger les SVG listes dans icons.txt depuis https://cdn.jsdelivr.net/npm/lucide-static@<version>/icons/<nom>.svg, puis
// node svg2axaml.mjs <dossier svg> <version> > ../../Icons.axaml
import fs from 'node:fs';
import path from 'node:path';

const [dir, version] = process.argv.slice(2);
const num = v => Number(v);
const fmt = v => { const r = Math.round(v * 1000) / 1000; return String(r); };

function attrs(tag) {
  const out = {};
  for (const m of tag.matchAll(/([a-zA-Z0-9-]+)="([^"]*)"/g)) out[m[1]] = m[2];
  return out;
}

function circle(cx, cy, r) {
  // Deux demi-arcs : cercle ferme
  return `M${fmt(cx - r)} ${fmt(cy)}A${fmt(r)} ${fmt(r)} 0 1 0 ${fmt(cx + r)} ${fmt(cy)}A${fmt(r)} ${fmt(r)} 0 1 0 ${fmt(cx - r)} ${fmt(cy)}Z`;
}
function ellipse(cx, cy, rx, ry) {
  return `M${fmt(cx - rx)} ${fmt(cy)}A${fmt(rx)} ${fmt(ry)} 0 1 0 ${fmt(cx + rx)} ${fmt(cy)}A${fmt(rx)} ${fmt(ry)} 0 1 0 ${fmt(cx - rx)} ${fmt(cy)}Z`;
}
function rect(x, y, w, h, rx, ry) {
  if (!rx && !ry) return `M${fmt(x)} ${fmt(y)}H${fmt(x + w)}V${fmt(y + h)}H${fmt(x)}Z`;
  rx = rx || ry; ry = ry || rx;
  rx = Math.min(rx, w / 2); ry = Math.min(ry, h / 2);
  return `M${fmt(x + rx)} ${fmt(y)}H${fmt(x + w - rx)}A${fmt(rx)} ${fmt(ry)} 0 0 1 ${fmt(x + w)} ${fmt(y + ry)}V${fmt(y + h - ry)}A${fmt(rx)} ${fmt(ry)} 0 0 1 ${fmt(x + w - rx)} ${fmt(y + h)}H${fmt(x + rx)}A${fmt(rx)} ${fmt(ry)} 0 0 1 ${fmt(x)} ${fmt(y + h - ry)}V${fmt(y + ry)}A${fmt(rx)} ${fmt(ry)} 0 0 1 ${fmt(x + rx)} ${fmt(y)}Z`;
}
function poly(points, close) {
  const p = points.trim().split(/[\s,]+/).map(num);
  let d = `M${fmt(p[0])} ${fmt(p[1])}`;
  for (let i = 2; i + 1 < p.length; i += 2) d += `L${fmt(p[i])} ${fmt(p[i + 1])}`;
  return close ? d + 'Z' : d;
}

// Chaque <path> SVG repart de l'origine ; une fois concatenes, un « m » relatif de tete deviendrait relatif au trace precedent :
// on le rend absolu (« m8 22 4-11 4 11 » → « M8 22 l4-11 4 11 », regle SVG du premier moveto).
function absoluteStart(d) {
  const tokens = d.match(/[a-zA-Z]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/g) || [];
  if (tokens[0] !== 'm') return d;
  const out = ['M', tokens[1], tokens[2]];
  let i = 3;
  if (i < tokens.length && !/[a-zA-Z]/.test(tokens[i])) out.push('l');
  for (; i < tokens.length; i++) out.push(tokens[i]);
  return out.join(' ');
}

const files = fs.readdirSync(dir).filter(f => f.endsWith('.svg')).sort();
const lines = [];
lines.push('<!-- Genere par Design/Icons/source/svg2axaml.mjs depuis lucide-static v' + version + ' (licence ISC, voir Design/Icons/LICENSE-Lucide.txt). Ne pas editer a la main. -->');
lines.push('<ResourceDictionary xmlns="https://github.com/avaloniaui" xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">');
for (const f of files) {
  const name = path.basename(f, '.svg');
  const svg = fs.readFileSync(path.join(dir, f), 'utf8');
  const parts = [];
  for (const m of svg.matchAll(/<(path|circle|rect|line|polyline|polygon|ellipse)\b([^>]*)\/?>/g)) {
    const a = attrs(m[2]);
    switch (m[1]) {
      case 'path': parts.push(absoluteStart(a.d)); break;
      case 'circle': parts.push(circle(num(a.cx), num(a.cy), num(a.r))); break;
      case 'ellipse': parts.push(ellipse(num(a.cx), num(a.cy), num(a.rx), num(a.ry))); break;
      case 'rect': parts.push(rect(num(a.x || 0), num(a.y || 0), num(a.width), num(a.height), num(a.rx || 0), num(a.ry || 0))); break;
      case 'line': parts.push(`M${fmt(num(a.x1))} ${fmt(num(a.y1))}L${fmt(num(a.x2))} ${fmt(num(a.y2))}`); break;
      case 'polyline': parts.push(poly(a.points, false)); break;
      case 'polygon': parts.push(poly(a.points, true)); break;
    }
  }
  lines.push(`  <StreamGeometry x:Key="Icon.${name}">${parts.join(' ')}</StreamGeometry>`);
}
lines.push('</ResourceDictionary>');
process.stdout.write(lines.join('\n') + '\n');
