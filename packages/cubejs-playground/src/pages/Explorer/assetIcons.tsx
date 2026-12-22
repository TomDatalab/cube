// The asset icons of the point map and of the list filter: small isometric-ish drawings of an
// FPSO, a fixed platform, a semi-submersible, an onshore base, a well and a plain pin. Our own
// drawings, in flat shades that read on satellite imagery and on light maps alike.

import type { AssetIcon } from './maps';

type Props = { kind: AssetIcon | ''; size?: number; className?: string };

const HULL = '#c2410c';
const DECK = '#e7e5e4';
const STEEL = '#57534e';
const YELLOW = '#f59e0b';
const GREEN = '#15803d';
const WATER = '#0ea5e9';

function Fpso() {
  return (
    <>
      <ellipse cx="24" cy="38" rx="21" ry="4" fill={WATER} opacity="0.35" />
      {/* hull */}
      <path d="M3 28 L41 24 L45 30 L8 35 Z" fill={HULL} />
      <path d="M3 28 L41 24 L41 21 L4 25 Z" fill={DECK} />
      {/* process modules */}
      <rect x="10" y="17" width="6" height="7" fill={STEEL} />
      <rect x="17" y="15" width="6" height="8" fill="#78716c" />
      <rect x="24" y="16" width="6" height="7" fill={STEEL} />
      {/* flare and accommodation */}
      <path d="M33 22 L34 8 L35 22 Z" fill={STEEL} />
      <path d="M34 8 q-2 -3 0 -6 q2 3 0 6" fill={YELLOW} />
      <rect x="37" y="15" width="5" height="7" fill="#fafaf9" stroke={STEEL} strokeWidth="0.6" />
    </>
  );
}

function Fixed() {
  return (
    <>
      <ellipse cx="24" cy="41" rx="15" ry="3.5" fill={WATER} opacity="0.35" />
      {/* jacket legs */}
      <path d="M13 40 L17 22 M35 40 L31 22 M19 41 L21 22 M29 41 L27 22" stroke={STEEL} strokeWidth="1.8" />
      <path d="M15 32 L33 32 M14 37 L34 37 M16 27 L32 27" stroke={STEEL} strokeWidth="1" />
      {/* topside */}
      <path d="M12 22 L36 22 L38 18 L14 18 Z" fill={YELLOW} />
      <rect x="16" y="11" width="7" height="7" fill={DECK} stroke={STEEL} strokeWidth="0.6" />
      <rect x="24" y="13" width="8" height="5" fill={HULL} />
      <path d="M34 18 L35 5 L36 18 Z" fill={STEEL} />
    </>
  );
}

function Semisub() {
  return (
    <>
      <ellipse cx="24" cy="40" rx="19" ry="3.5" fill={WATER} opacity="0.35" />
      {/* pontoons and columns */}
      <rect x="7" y="35" width="34" height="4" rx="2" fill={HULL} />
      <rect x="11" y="23" width="5" height="13" fill={YELLOW} />
      <rect x="32" y="23" width="5" height="13" fill={YELLOW} />
      <rect x="21.5" y="25" width="5" height="11" fill="#d97706" />
      {/* deck */}
      <path d="M8 23 L40 23 L42 19 L10 19 Z" fill={DECK} />
      <rect x="13" y="12" width="8" height="7" fill={STEEL} />
      <path d="M26 19 L28 4 L30 19 Z" fill={STEEL} />
      <rect x="32" y="13" width="6" height="6" fill="#fafaf9" stroke={STEEL} strokeWidth="0.6" />
    </>
  );
}

function Onshore() {
  return (
    <>
      <ellipse cx="24" cy="40" rx="18" ry="3.5" fill={GREEN} opacity="0.35" />
      <path d="M6 38 L24 30 L42 38 L24 44 Z" fill="#a3a3a3" />
      {/* building */}
      <path d="M12 33 L12 22 L26 17 L26 28 Z" fill="#f5f5f4" />
      <path d="M26 28 L26 17 L36 21 L36 32 Z" fill="#d6d3d1" />
      <path d="M12 22 L26 17 L36 21 L22 26 Z" fill={GREEN} />
      {/* tower */}
      <path d="M38 34 L40 8 L42 34" stroke={STEEL} strokeWidth="1.4" fill="none" />
      <path d="M38.6 26 L41.4 26 M39.2 18 L40.8 18" stroke={STEEL} strokeWidth="1" />
    </>
  );
}

function Well() {
  return (
    <>
      <ellipse cx="24" cy="40" rx="12" ry="3" fill={WATER} opacity="0.35" />
      <path d="M16 39 L24 6 L32 39" stroke={STEEL} strokeWidth="2" fill="none" />
      <path d="M18.5 30 L29.5 30 M20.5 22 L27.5 22 M22.4 14 L25.6 14" stroke={STEEL} strokeWidth="1.2" />
      <rect x="20" y="36" width="8" height="4" fill={HULL} />
    </>
  );
}

function Pin() {
  return (
    <>
      <ellipse cx="24" cy="42" rx="7" ry="2.5" fill="#000" opacity="0.25" />
      <path d="M24 42 C14 28 12 24 12 18 a12 12 0 0 1 24 0 c0 6 -2 10 -12 24 Z" fill={GREEN} stroke="#fff" strokeWidth="2" />
      <circle cx="24" cy="18" r="4.5" fill="#fff" />
    </>
  );
}

const DRAWINGS: Record<AssetIcon, () => JSX.Element> = {
  fpso: Fpso, fixed: Fixed, semisub: Semisub, onshore: Onshore, well: Well, pin: Pin,
};

/** An asset's icon, `size` pixels wide. */
export function AssetIconView({ kind, size = 40, className }: Props) {
  const Drawing = DRAWINGS[kind || 'pin'];
  return (
    <svg viewBox="0 0 48 48" width={size} height={size} className={className} aria-hidden="true" data-icon={kind || 'pin'}>
      <Drawing />
    </svg>
  );
}

/** A wellhead ("christmas tree") in lines of the current color: for a well's badge on the map. */
export function WellheadGlyph({ size = 18, className }: { size?: number; className?: string }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} className={className} aria-hidden="true" data-icon="wellhead" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round">
      <path d="M12 3v18M8 4h8M7 9h10M9 9v4h6V9M6 15h12M8 21h8" />
    </svg>
  );
}
