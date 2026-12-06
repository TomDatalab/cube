// File-manager icons for the Dashboards panel: a two-tone folder and a dashboard sheet with a
// small preview of charts on it. Like a desktop's icons they keep their colors in both themes;
// at 24px and below they drop the detail that would only blur.

import { useId } from 'react';

import { DASHBOARD_PALETTES } from '../../QueryBuilderV2/utils/chart-colors';
import type { ChartSpec } from './dashboards';
import { previewBoxes } from './dashboardPreview';
import { Thumb } from './thumbs';

const FOLDER = {
  back: '#e0a526',
  front: '#ffc83d',
  light: '#ffe28a',
  edge: '#c98a0f',
};

const SHEET = {
  paper: '#f1f4f9',
  card: '#ffffff',
  edge: '#c4ccd8',
  header: '#2f5597',
  blue: '#2f5597',
  teal: '#19bfad',
  sky: '#8fb4e6',
  amber: '#f59e0b',
  grid: '#e2e8f0',
};

export function FolderGlyph({ size, restricted }: { size: number; restricted?: boolean }) {
  const id = `fg${useId().replace(/[^a-zA-Z0-9]/g, '')}`;
  const small = size <= 24;
  return (
    <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden focusable="false" data-icon="folder">
      <defs>
        <linearGradient id={`${id}-front`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor={FOLDER.light} />
          <stop offset="0.18" stopColor={FOLDER.front} />
          <stop offset="1" stopColor={FOLDER.front} />
        </linearGradient>
      </defs>
      {/* The back with its tab. */}
      <path
        d="M4 15a5 5 0 0 1 5-5h15.5a5 5 0 0 1 3.6 1.5L32 15.5h23a5 5 0 0 1 5 5V49a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5Z"
        fill={FOLDER.back}
      />
      {/* A sheet peeking out. */}
      {small ? null : <rect x="9" y="19" width="46" height="20" rx="2" fill={SHEET.paper} />}
      {/* The front. */}
      <path
        d={small ? 'M4 24a4 4 0 0 1 4-4h48a4 4 0 0 1 4 4v25a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5Z' : 'M4 26a4 4 0 0 1 4-4h48a4 4 0 0 1 4 4v23a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5Z'}
        fill={`url(#${id}-front)`}
        stroke={FOLDER.edge}
        strokeOpacity="0.35"
        strokeWidth={small ? 0 : 1}
      />
      {restricted ? <LockBadge small={small} /> : null}
    </svg>
  );
}

export function DashboardGlyph({ size }: { size: number }) {
  const small = size <= 24;
  if (small) {
    // A sheet, its title bar and three bars.
    return (
      <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden focusable="false" data-icon="dashboard">
        <rect x="6" y="8" width="52" height="48" rx="7" fill={SHEET.paper} stroke={SHEET.edge} strokeWidth="3" />
        <path d="M6 15a7 7 0 0 1 7-7h38a7 7 0 0 1 7 7v4H6Z" fill={SHEET.header} />
        <rect x="15" y="36" width="8" height="13" rx="1.5" fill={SHEET.teal} />
        <rect x="28" y="28" width="8" height="21" rx="1.5" fill={SHEET.blue} />
        <rect x="41" y="32" width="8" height="17" rx="1.5" fill={SHEET.sky} />
      </svg>
    );
  }
  return (
    <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden focusable="false" data-icon="dashboard">
      {/* The sheet and its title bar. */}
      <rect x="5" y="8" width="54" height="48" rx="5" fill={SHEET.paper} stroke={SHEET.edge} strokeWidth="1" />
      <path d="M5 13a5 5 0 0 1 5-5h44a5 5 0 0 1 5 5v3H5Z" fill={SHEET.header} />
      <circle cx="9.5" cy="12" r="1.2" fill={SHEET.paper} opacity="0.8" />
      <circle cx="13.5" cy="12" r="1.2" fill={SHEET.paper} opacity="0.6" />
      {/* Two KPI cards. */}
      <rect x="9" y="20" width="21" height="8" rx="1.5" fill={SHEET.grid} />
      <rect x="11" y="22.5" width="9" height="3" rx="1" fill={SHEET.blue} />
      <rect x="34" y="20" width="21" height="8" rx="1.5" fill={SHEET.grid} />
      <rect x="36" y="22.5" width="12" height="3" rx="1" fill={SHEET.teal} />
      {/* A column chart. */}
      <rect x="9" y="32" width="21" height="20" rx="1.5" fill="none" stroke={SHEET.grid} strokeWidth="1" />
      <rect x="12" y="43" width="3.5" height="7" rx="0.6" fill={SHEET.teal} />
      <rect x="17" y="38" width="3.5" height="12" rx="0.6" fill={SHEET.blue} />
      <rect x="22" y="41" width="3.5" height="9" rx="0.6" fill={SHEET.sky} />
      {/* A line chart and a donut. */}
      <rect x="34" y="32" width="21" height="9" rx="1.5" fill="none" stroke={SHEET.grid} strokeWidth="1" />
      <polyline points="36,39 40,36 44,37.5 48,34.5 53,35.5" fill="none" stroke={SHEET.blue} strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
      <rect x="34" y="43" width="21" height="9" rx="1.5" fill="none" stroke={SHEET.grid} strokeWidth="1" />
      <circle cx="39.5" cy="47.5" r="2.6" fill="none" stroke={SHEET.sky} strokeWidth="1.6" />
      <path d="M39.5 44.9a2.6 2.6 0 0 1 2.6 2.6" fill="none" stroke={SHEET.amber} strokeWidth="1.6" />
      <rect x="44.5" y="45.5" width="8" height="1.6" rx="0.8" fill={SHEET.grid} />
      <rect x="44.5" y="48.5" width="5" height="1.6" rx="0.8" fill={SHEET.grid} />
    </svg>
  );
}

// The sheet's area for the charts, in the icon's 64 unit box: below the title bar.
const AREA = { x: 7, y: 18, w: 50, h: 36 };

/** A dashboard's real thumbnail: its charts where they are, each drawn as its visual in its
 * palette, the top of the dashboard when it is taller than the sheet. */
export function DashboardThumbnail({ charts, size, name }: { charts: ChartSpec[]; size: number; name?: string }) {
  const clip = `th${useId().replace(/[^a-zA-Z0-9]/g, '')}`;
  const scale = AREA.w / 100;
  const height = (AREA.h / AREA.w) * 100;
  const boxes = previewBoxes(charts, height);
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 64 64"
      aria-hidden
      focusable="false"
      data-icon="dashboard-thumbnail"
      data-charts={boxes.length}
    >
      <defs>
        {/* In the charts' own units (the group it clips is translated and scaled). */}
        <clipPath id={clip}>
          <rect x={0} y={0} width={100} height={height} />
        </clipPath>
      </defs>
      <rect x="5" y="8" width="54" height="48" rx="3" fill={SHEET.paper} stroke={SHEET.edge} strokeWidth="0.6" />
      <path d="M5 11a3 3 0 0 1 3-3h48a3 3 0 0 1 3 3v4H5Z" fill={SHEET.header} />
      {name ? <title>{name}</title> : null}
      <g clipPath={`url(#${clip})`} transform={`translate(${AREA.x} ${AREA.y}) scale(${scale})`}>
        {boxes.map((b, i) => <PreviewChart key={b.id} box={b} index={i} />)}
      </g>
      {boxes.length === 0 ? (
        <text x="32" y="38" textAnchor="middle" fontSize="5" fill={SHEET.edge}>Empty</text>
      ) : null}
    </svg>
  );
}

// One chart of a thumbnail: its card, and its visual (or text lines, or a picture) inside.
function PreviewChart({ box, index }: { box: ReturnType<typeof previewBoxes>[number]; index: number }) {
  const { chart } = box;
  const palette = DASHBOARD_PALETTES[chart.format?.palette as keyof typeof DASHBOARD_PALETTES] ?? DASHBOARD_PALETTES.bossa;
  const color = palette[index % 3];
  // The visual's 32 × 24 drawing filling the card, stretched at most 2.5 times one way, centered.
  let sx = (box.w * 0.86) / 32;
  let sy = (box.h * 0.76) / 24;
  if (sx > sy * 2.5) sx = sy * 2.5;
  if (sy > sx * 2.5) sy = sx * 2.5;
  const cx = box.x + (box.w - 32 * sx) / 2;
  const cy = box.y + (box.h - 24 * sy) / 2;
  let inside;
  if (chart.visual === 'text') {
    const lines = Math.max(1, Math.min(4, Math.floor(box.h / 5)));
    inside = (
      <g fill={SHEET.edge}>
        {Array.from({ length: lines }, (_, i) => (
          <rect key={i} x={box.x + 2} y={box.y + 2 + i * 4.5} width={(box.w - 4) * (i === lines - 1 && lines > 1 ? 0.6 : 1)} height={2.2} rx={1.1} />
        ))}
      </g>
    );
  } else if (chart.visual === 'image') {
    inside = (
      <g>
        <rect x={box.x + 1} y={box.y + 1} width={box.w - 2} height={box.h - 2} rx={1.5} fill={SHEET.sky} opacity={0.35} />
        <path
          d={`M${box.x + 2} ${box.y + box.h - 2} L${box.x + box.w * 0.4} ${box.y + box.h * 0.45} L${box.x + box.w * 0.6} ${box.y + box.h * 0.7} L${box.x + box.w * 0.75} ${box.y + box.h * 0.55} L${box.x + box.w - 2} ${box.y + box.h - 2} Z`}
          fill={SHEET.teal}
          opacity={0.7}
        />
      </g>
    );
  } else {
    inside = (
      <g transform={`translate(${cx} ${cy}) scale(${sx} ${sy})`} style={{ color }}>
        <Thumb visual={chart.visual} format={chart.format} />
      </g>
    );
  }
  return (
    <g data-visual={chart.visual}>
      <rect x={box.x} y={box.y} width={box.w} height={box.h} rx={1.5} fill={SHEET.card} stroke={SHEET.edge} strokeWidth={0.7} />
      {inside}
    </g>
  );
}

// A padlock on a round badge at the bottom right, in the page's own colors; bigger on a small
// icon, where it would be a dot.
function LockBadge({ small }: { small: boolean }) {
  return (
    <g data-icon="lock" transform={small ? 'translate(46 45) scale(1.5) translate(-51 -49)' : undefined}>
      <circle cx="51" cy="49" r="11" fill="var(--background)" stroke="var(--border)" strokeWidth="1" />
      <rect x="45" y="47" width="12" height="9" rx="2" fill="var(--foreground)" />
      <path d="M47.5 47v-2.5a3.5 3.5 0 0 1 7 0V47" fill="none" stroke="var(--foreground)" strokeWidth="2" />
    </g>
  );
}

/** A form: a sheet with labeled fields, a checkbox and a button. */
export function FormGlyph({ size }: { size: number }) {
  const small = size <= 24;
  if (small) {
    return (
      <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden focusable="false" data-icon="form">
        <rect x="8" y="5" width="48" height="54" rx="7" fill={SHEET.paper} stroke={SHEET.edge} strokeWidth="3" />
        <rect x="16" y="15" width="32" height="7" rx="2" fill={SHEET.card} stroke={SHEET.blue} strokeWidth="2.5" />
        <rect x="16" y="28" width="32" height="7" rx="2" fill={SHEET.card} stroke={SHEET.blue} strokeWidth="2.5" />
        <rect x="16" y="43" width="16" height="8" rx="2.5" fill={SHEET.teal} />
      </svg>
    );
  }
  return (
    <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden focusable="false" data-icon="form">
      <rect x="8" y="4" width="48" height="56" rx="5" fill={SHEET.paper} stroke={SHEET.edge} strokeWidth="1" />
      <path d="M8 9a5 5 0 0 1 5-5h38a5 5 0 0 1 5 5v3H8Z" fill={SHEET.header} />
      {/* Two labeled text boxes. */}
      <rect x="13" y="16" width="14" height="2" rx="1" fill={SHEET.sky} />
      <rect x="13" y="20" width="38" height="6" rx="1.5" fill={SHEET.card} stroke={SHEET.grid} strokeWidth="1" />
      <rect x="13" y="29" width="10" height="2" rx="1" fill={SHEET.sky} />
      <rect x="13" y="33" width="38" height="6" rx="1.5" fill={SHEET.card} stroke={SHEET.grid} strokeWidth="1" />
      {/* A checked box and its label. */}
      <rect x="13" y="43" width="5" height="5" rx="1" fill={SHEET.blue} />
      <polyline points="14.2,45.6 15.4,46.8 17,44.4" fill="none" stroke={SHEET.card} strokeWidth="1" strokeLinecap="round" strokeLinejoin="round" />
      <rect x="21" y="44.5" width="16" height="2" rx="1" fill={SHEET.grid} />
      {/* The button. */}
      <rect x="37" y="51" width="14" height="5" rx="1.5" fill={SHEET.teal} />
    </svg>
  );
}
