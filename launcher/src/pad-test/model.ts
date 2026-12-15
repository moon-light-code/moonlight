import face from './controller.svg?raw'
import { esc } from '../ui'
import { zones, type Zone } from './guide'

// The WebView permits self-hosted images only. Vite can turn small SVG
// assets into data URLs, so inline our own trusted markup. The two diagrams
// coexist in the document and need independent paint and symbol IDs.
export const thumbnail = face.replaceAll('pt-body-', 'pt-mini-')

// The diagram and all five hit regions share the same 1536 × 1024
// coordinates. Never mirror the hardware when the UI language is RTL.
const outline = 'M268 198 C270 177 267 168 279 158 C294 95 330 73 397 77 Q459 79 466 147 Q475 152 475 165 Q768 148 1061 165 Q1062 152 1070 147 Q1077 79 1139 77 C1206 73 1242 95 1257 158 C1269 168 1266 177 1268 198 L1280 198 C1362 325 1449 604 1425 791 C1415 881 1382 942 1313 952 C1247 962 1205 866 1148 751 Q1124 703 1101 700 Q1083 693 1036 701 Q969 744 902 696 Q768 689 634 696 Q567 744 500 701 Q453 693 435 700 Q412 703 388 751 C331 866 289 962 223 952 C154 942 121 881 111 791 C87 604 174 325 256 198 Z'
const cap = 'M282 156 C300 96 332 77 394 78 Q456 79 463 146 Q389 131 282 156 Z'
const grip = 'M151 538 Q216 574 314 548 Q374 535 411 572 C356 641 274 798 230 937 C157 940 120 851 118 772 Q109 665 151 538 Z'
const grille = [[717,488],[742,488],[768,488],[793,488],[818,488],[730,510],[755,510],[781,510],[806,510]]
const rings = '<path d="M202 664q-42 54 0 108 M226 682q-27 36 0 72 M293 664q42 54 0 108 M269 682q27 36 0 72"/><circle cx="248" cy="718" r="8" fill="currentColor"/>'

function shape(zone: Zone) {
  if (zone === 'speaker') {
    return `<rect class="pt-fill" x="678" y="461" width="180" height="78" rx="38"/>
      <g class="pt-symbol">${grille.map(([x,y]) => `<circle cx="${x}" cy="${y}" r="9" fill="currentColor"/>`).join('')}</g>`
  }
  const flip = zone === 'right' || zone === 'r2'
  const trigger = zone === 'l2' || zone === 'r2'
  return `<g transform="${flip ? 'translate(1536 0) scale(-1 1)' : ''}">
    <path class="pt-fill" d="${trigger ? cap : grip}"/>
    ${trigger ? '' : `<g class="pt-symbol" transform="translate(26 98) scale(.86)" fill="none" stroke="currentColor" stroke-width="10" stroke-linecap="round">${rings}</g>`}
  </g>${trigger ? `<text class="pt-symbol" x="${flip ? 1160 : 376}" y="128" text-anchor="middle" font-size="44" font-weight="700" fill="currentColor">${zone.toUpperCase()}</text>` : ''}`
}

export function model(names: Record<Zone, string>) {
  return `<div class="pt-model" dir="ltr">
    <svg viewBox="0 0 1536 1024" aria-hidden="true">
      <defs>
        <clipPath id="pt-shell"><path d="${outline}"/></clipPath>
        <linearGradient id="pt-blue" x1=".25" y1="0" x2=".5" y2="1">
          <stop stop-color="#70d5ff"/><stop offset="1" stop-color="#1377ff"/>
        </linearGradient>
      </defs>
      <g clip-path="url(#pt-shell)" opacity=".95">${face}</g>
      <path d="${outline}" fill="none" stroke="#b6c9df" stroke-width="3.4" opacity=".74"/>
      ${zones.map(zone => `<g data-part="${zone}">${shape(zone)}</g>`).join('')}
    </svg>
    ${zones.map(zone => `<button class="pt-hot" type="button" data-select="${zone}" tabindex="-1" aria-label="${esc(names[zone])}" title="${esc(names[zone])}"></button>`).join('')}
  </div>`
}
