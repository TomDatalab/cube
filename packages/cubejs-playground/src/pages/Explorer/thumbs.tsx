// A tiny drawing of each example: its visual with the Format options that make
// it (dashed, triangles, half pie, reference line...), so the gallery reads as
// icons. Drawn in currentColor; the second series is the same color, lighter.

import { ReactNode, useId } from 'react';

import { ChartFormat } from './dashboards';
import { VisualId } from './visuals';

const W = 32;
const H = 24;
const BASE = 21;
const UP = [14, 8, 11, 5, 9, 3];
const DOWN = [6, 11, 7, 13, 9, 15];

const pts = (ys: number[], x0 = 3, x1 = 29) => ys.map((y, i) => [x0 + ((x1 - x0) * i) / (ys.length - 1), y] as const);

function path(ys: number[], curve: ChartFormat['curve'] | undefined) {
  const p = pts(ys);
  if (curve === 'step') {
    return p.map(([x, y], i) => (i === 0 ? `M${x},${y}` : `H${x}V${y}`)).join('');
  }
  if (curve === 'linear') return p.map(([x, y], i) => `${i ? 'L' : 'M'}${x},${y}`).join('');
  // A smooth curve through the points.
  return p.map(([x, y], i) => {
    if (!i) return `M${x},${y}`;
    const [px, py] = p[i - 1];
    const mx = (px + x) / 2;
    return `C${mx},${py} ${mx},${y} ${x},${y}`;
  }).join('');
}

const arc = (cx: number, cy: number, r: number, a0: number, a1: number, inner = 0) => {
  const rad = (a: number) => (a * Math.PI) / 180;
  const p = (rr: number, a: number) => `${cx + rr * Math.cos(rad(a))},${cy - rr * Math.sin(rad(a))}`;
  const large = Math.abs(a1 - a0) > 180 ? 1 : 0;
  const sweep = a1 < a0 ? 1 : 0;
  if (!inner) return `M${cx},${cy}L${p(r, a0)}A${r},${r} 0 ${large} ${sweep} ${p(r, a1)}Z`;
  return `M${p(r, a0)}A${r},${r} 0 ${large} ${sweep} ${p(r, a1)}L${p(inner, a1)}A${inner},${inner} 0 ${large} ${1 - sweep} ${p(inner, a0)}Z`;
};

function Bars({
  heights, horizontal, shape, stacked, background, f, fill,
}: { heights: number[]; horizontal?: boolean; shape?: ChartFormat['barShape']; stacked?: boolean; background?: boolean; f: Partial<ChartFormat>; fill: string }) {
  const n = heights.length;
  const band = 26 / n;
  return (
    <g>
      {heights.map((h, i) => {
        const x = 3 + i * band + band * 0.18;
        const w = band * 0.64;
        if (horizontal) {
          const y = 3 + i * (18 / n) + 0.6;
          const hh = (18 / n) * 0.64;
          return (
            <g key={i}>
              {background ? <rect x={3} y={y} width={26} height={hh} fill="currentColor" opacity={0.12} /> : null}
              <rect x={3} y={y} width={h * 1.4} height={hh} rx={f.barShape === 'square' ? 0 : 1} fill={fill} />
              {stacked ? <rect x={3 + h * 1.4} y={y} width={(20 - h) * 0.5} height={hh} fill="currentColor" opacity={0.45} /> : null}
            </g>
          );
        }
        const top = BASE - h;
        return (
          <g key={i}>
            {background ? <rect x={x} y={3} width={w} height={BASE - 3} fill="currentColor" opacity={0.12} /> : null}
            {shape === 'triangle'
              ? <path d={`M${x},${BASE} L${x + w / 2},${top} L${x + w},${BASE} Z`} fill={fill} />
              : <rect x={x} y={top} width={w} height={h} rx={shape === 'square' ? 0 : 1} fill={fill} />}
            {stacked ? <rect x={x} y={top - h * 0.55} width={w} height={h * 0.55} fill="currentColor" opacity={0.45} /> : null}
            {f.labels ? (
              f.labelBackground
                ? <rect x={x - 0.5} y={top - (stacked ? h * 0.55 : 0) - 4} width={w + 1} height={3} rx={1.5} fill="currentColor" />
                : <rect x={x + w / 4} y={top - (stacked ? h * 0.55 : 0) - 3} width={w / 2} height={1.4} fill="currentColor" />
            ) : null}
          </g>
        );
      })}
    </g>
  );
}

/** The example's icon. */
export function Thumb({ visual, format = {}, multiX }: { visual: VisualId; format?: Partial<ChartFormat>; multiX?: boolean }) {
  const id = useId().replace(/:/g, '');
  const f = format;
  let fill = 'currentColor';
  const defs: ReactNode[] = [];
  if (f.fill === 'gradient') {
    defs.push(
      <linearGradient key="g" id={`g${id}`} x1="0" y1="0" x2="0" y2="1">
        <stop offset="0" stopColor="currentColor" stopOpacity={1} />
        <stop offset="1" stopColor="currentColor" stopOpacity={0.2} />
      </linearGradient>,
    );
    fill = `url(#g${id})`;
  } else if (f.fill === 'pattern') {
    defs.push(
      <pattern key="p" id={`p${id}`} width="3" height="3" patternUnits="userSpaceOnUse" patternTransform="rotate(45)">
        <rect width="3" height="3" fill="currentColor" opacity={0.25} />
        <line x1="0" y1="0" x2="0" y2="3" stroke="currentColor" strokeWidth="1.6" />
      </pattern>,
    );
    fill = `url(#p${id})`;
  }

  const axis = <line x1={2} y1={BASE + 0.5} x2={30} y2={BASE + 0.5} stroke="currentColor" strokeOpacity={0.35} strokeWidth={0.8} />;
  const extras: ReactNode[] = [];
  if (f.reference && f.reference !== 'none') {
    const y = f.reference === 'zero' ? 13 : 9;
    extras.push(<line key="ref" x1={2} x2={30} y1={y} y2={y} stroke="currentColor" strokeWidth={0.8} strokeDasharray={f.reference === 'zero' ? undefined : '2 1.5'} opacity={0.8} />);
  }
  if (f.brush) extras.push(<rect key="brush" x={8} y={22} width={14} height={1.8} rx={0.9} fill="currentColor" opacity={0.6} />);
  if (f.zoom) extras.push(<rect key="zoom" x={11} y={3} width={9} height={18} fill="currentColor" opacity={0.12} />);
  if (f.trendLine) extras.push(<line key="trend" x1={3} y1={18} x2={29} y2={6} stroke="currentColor" strokeWidth={0.9} strokeDasharray="2 1.5" />);
  if (multiX) extras.push(<g key="x2" stroke="currentColor" strokeOpacity={0.4} strokeWidth={0.8}><line x1={9} x2={9} y1={22} y2={24} /><line x1={23} x2={23} y1={22} y2={24} /></g>);
  if (f.xAngle) extras.push(<g key="tilt" stroke="currentColor" strokeOpacity={0.5} strokeWidth={0.8}>{[6, 12, 18, 24].map((x) => <line key={x} x1={x} y1={22} x2={x - 2} y2={24} />)}</g>);
  if (f.duration === 'slow' || f.animateOnScroll) extras.push(<path key="motion" d="M26,2 L30,4 L26,6 Z" fill="currentColor" opacity={0.7} />);
  if (f.legend === 'right') extras.push(<g key="lg" fill="currentColor" opacity={0.6}><rect x={27} y={6} width={3} height={1.5} /><rect x={27} y={10} width={3} height={1.5} /></g>);
  if (f.legend === 'top') extras.push(<g key="lg" fill="currentColor" opacity={0.6}><rect x={8} y={0.5} width={5} height={1.5} rx={0.75} /><rect x={17} y={0.5} width={5} height={1.5} rx={0.75} /></g>);

  let body: ReactNode = null;
  const line = (ys: number[], o: { dash?: boolean; opacity?: number } = {}) => (
    <path d={path(ys, f.curve)} fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeDasharray={o.dash || f.dashed ? '2.5 1.5' : undefined} opacity={o.opacity ?? 1} />
  );
  const dots = (ys: number[]) => (f.dots && f.dots !== 'none'
    ? pts(ys).map(([x, y]) => <circle key={x} cx={x} cy={y} r={f.dots === 'ring' ? 1.4 : 1.1} fill={f.dots === 'ring' ? 'var(--card, transparent)' : 'currentColor'} stroke="currentColor" strokeWidth={0.8} />)
    : null);

  switch (visual) {
    case 'line': {
      body = (
        <g transform={f.vertical ? `rotate(90 16 12) translate(4 -4) scale(0.75 1.33)` : undefined}>
          {axis}
          {line(UP)}
          {f.biaxial ? line(DOWN, { opacity: 0.45 }) : null}
          {f.labels ? pts(UP).map(([x, y]) => <rect key={x} x={x - 1.5} y={y - 4} width={3} height={2} rx={1} fill="currentColor" opacity={f.labelBackground ? 1 : 0.5} />) : null}
          {dots(UP)}
        </g>
      );
      break;
    }
    case 'area':
    case 'stackedArea':
    case 'percentArea':
    case 'rangeArea': {
      const top = visual === 'percentArea' ? [3, 3, 3, 3, 3, 3] : UP;
      const d = `${path(top, f.curve)}L29,${BASE}L3,${BASE}Z`;
      body = (
        <g transform={f.vertical ? 'rotate(90 16 12) translate(4 -4) scale(0.75 1.33)' : undefined}>
          {axis}
          {f.fillByValue ? (
            <>
              <path d={`${path([10, 6, 9, 14, 17, 15], f.curve)}L29,13L3,13Z`} fill="currentColor" opacity={0.55} />
              <line x1={2} x2={30} y1={13} y2={13} stroke="currentColor" strokeWidth={0.6} />
            </>
          ) : null}
          {!f.fillByValue && visual === 'rangeArea' ? <path d={`${path(UP, f.curve)}L29,10L22,15L15,13L8,18L3,19Z`} fill="currentColor" opacity={0.45} /> : null}
          {!f.fillByValue && visual !== 'rangeArea' ? <path d={d} fill={fill === 'currentColor' ? 'currentColor' : fill} opacity={fill === 'currentColor' ? 0.35 : 1} /> : null}
          {visual === 'stackedArea' || visual === 'percentArea' ? <path d={`${path([17, 14, 16, 12, 15, 13], f.curve)}L29,${BASE}L3,${BASE}Z`} fill="currentColor" opacity={0.6} /> : null}
          {!f.fillByValue && visual !== 'percentArea' ? line(UP) : null}
          {dots(UP)}
        </g>
      );
      break;
    }
    case 'column':
    case 'stackedColumn':
    case 'percentColumn':
      body = (
        <>
          {axis}
          {f.stackBySign ? (
            <>
              <Bars heights={[6, 9, 5, 8]} f={f} fill={fill} />
              {[0, 1, 2, 3].map((i) => <rect key={i} x={3 + i * 6.5 + 1.2} y={13} width={4.2} height={[4, 2, 5, 3][i]} fill="currentColor" opacity={0.45} />)}
            </>
          ) : (
            <Bars heights={visual === 'percentColumn' ? [10, 12, 9, 11] : [8, 14, 6, 11]} f={f} fill={fill} shape={f.barShape} stacked={visual !== 'column'} background={f.barBackground} />
          )}
          {f.biaxial ? <path d={path([12, 9, 10, 6], 'linear').replace(/,/g, ',')} fill="none" stroke="currentColor" strokeWidth={1.2} opacity={0.6} /> : null}
        </>
      );
      break;
    case 'bar':
    case 'stackedBar':
    case 'percentBar':
      body = <Bars heights={[14, 9, 12, 6]} horizontal f={f} fill={fill} stacked={visual !== 'bar'} background={f.barBackground} />;
      break;
    case 'combo':
      body = (
        <g transform={f.vertical ? 'rotate(90 16 12) translate(4 -4) scale(0.75 1.33)' : undefined}>
          {axis}
          <Bars heights={[8, 12, 7, 10]} f={f} fill={fill} />
          {f.comboLine === 'area' ? <path d={`${path(UP, f.curve)}L29,${BASE}L3,${BASE}Z`} fill="currentColor" opacity={0.2} /> : null}
          {line([12, 6, 9, 4, 8, 3], { opacity: 0.9 })}
          {f.axisTitles ? <><rect x={0} y={8} width={1.2} height={8} fill="currentColor" opacity={0.6} /><rect x={12} y={22.6} width={8} height={1.2} fill="currentColor" opacity={0.6} /></> : null}
        </g>
      );
      break;
    case 'waterfall':
      body = (
        <>
          {axis}
          {[[3, 13, 21], [9, 8, 13], [15, 8, 11], [21, 11, 15], [27, 6, 21]].map(([x, y0, y1], i) => <rect key={x} x={x - 2} y={y0} width={4} height={y1 - y0} fill="currentColor" opacity={i === 2 || i === 3 ? 0.45 : 1} />)}
        </>
      );
      break;
    case 'pyramid':
      body = (
        <>
          <line x1={16} y1={2} x2={16} y2={22} stroke="currentColor" strokeOpacity={0.4} />
          {[4, 7, 10, 13, 16, 19].map((y, i) => (
            <g key={y}>
              <rect x={16 - (4 + i * 1.8)} y={y} width={4 + i * 1.8} height={2.2} fill="currentColor" />
              <rect x={16} y={y} width={3.5 + i * 1.6} height={2.2} fill="currentColor" opacity={0.45} />
            </g>
          ))}
        </>
      );
      break;
    case 'rangeBar':
    case 'timeline':
      body = visual === 'timeline'
        ? <>{[[4, 14], [9, 20], [15, 27], [6, 12]].map(([a, b], i) => <rect key={a + b} x={a} y={3 + i * 5} width={b - a} height={3} rx={1} fill="currentColor" opacity={i % 2 ? 0.55 : 1} />)}</>
        : <>{axis}{[[8, 17], [5, 13], [10, 19], [4, 11]].map(([a, b], i) => <rect key={a + b} x={4 + i * 6.5} y={a} width={4} height={b - a} rx={1} fill="currentColor" />)}{f.barBackground ? [0, 1, 2, 3].map((i) => <rect key={i} x={4 + i * 6.5} y={3} width={4} height={18} fill="currentColor" opacity={0.12} />) : null}</>;
      break;
    case 'candlestick':
      body = (
        <>
          {axis}
          {[[6, 4, 9, 14, 17, 1], [12, 7, 10, 15, 18, 0], [18, 3, 6, 11, 14, 1], [24, 5, 8, 12, 16, 0]].map(([x, hi, o, c, lo, up]) => (
            <g key={x} stroke="currentColor" fill="currentColor">
              <line x1={x} x2={x} y1={hi} y2={lo} strokeWidth={0.8} />
              <rect x={x - 2} y={o} width={4} height={c - o} fillOpacity={up ? 1 : 0.3} strokeWidth={0.6} />
            </g>
          ))}
        </>
      );
      break;
    case 'boxPlot':
      body = (
        <>
          {axis}
          {[[8, 4, 8, 11, 14, 19], [16, 3, 7, 9, 12, 18], [24, 6, 9, 12, 15, 20]].map(([x, a, q1, m, q3, b]) => (
            <g key={x} stroke="currentColor" strokeWidth={0.8} fill="currentColor">
              <line x1={x} x2={x} y1={a} y2={b} />
              <rect x={x - 3} y={q1} width={6} height={q3 - q1} fillOpacity={0.3} />
              <line x1={x - 3} x2={x + 3} y1={m} y2={m} strokeWidth={1.4} />
            </g>
          ))}
        </>
      );
      break;
    case 'scatter':
    case 'bubble': {
      const p = [[6, 16, 1.4], [10, 12, 2.4], [14, 13, 1.6], [18, 8, 3], [22, 9, 1.8], [26, 5, 2.6]];
      body = (
        <>
          {axis}
          <line x1={2.5} y1={2} x2={2.5} y2={BASE} stroke="currentColor" strokeOpacity={0.35} strokeWidth={0.8} />
          {f.jointLine ? <path d={`M${p.map(([x, y]) => `${x},${y}`).join('L')}`} fill="none" stroke="currentColor" strokeWidth={0.9} /> : null}
          {p.map(([x, y, r], i) => <circle key={x} cx={x} cy={y} r={visual === 'bubble' ? r : 1.4} fill="currentColor" opacity={f.legend && f.legend !== 'none' && i % 2 ? 0.45 : visual === 'bubble' ? 0.6 : 1} />)}
          {f.labels ? p.map(([x, y]) => <rect key={x} x={x - 1.5} y={y - 4.5} width={3} height={1.3} fill="currentColor" opacity={0.6} />) : null}
        </>
      );
      break;
    }
    case 'pie':
    case 'donut':
    case 'nightingale':
    case 'twoLevelPie': {
      const half = f.pieAngle === 'half';
      const cx = 16;
      const cy = half ? 19 : 12;
      const r = half ? 14 : 10;
      const inner = visual === 'donut' ? r * 0.55 : 0;
      const gap = f.padAngle && f.padAngle > 3 ? 8 : 0;
      const cuts = half ? [180, 110, 60, 0] : [90, -40, -150, -270];
      const slices = cuts.slice(0, -1).map((a, i) => [a - gap / 2, cuts[i + 1] + gap / 2] as const);
      body = (
        <>
          {visual === 'nightingale'
            ? [[90, 0, 10], [0, -90, 7], [-90, -180, 9], [-180, -270, 5]].map(([a, b, rr], i) => <path key={a} d={arc(16, 12, rr, a, b + 2)} fill="currentColor" opacity={1 - i * 0.2} />)
            : slices.map(([a, b], i) => <path key={a} d={arc(cx, cy, visual === 'twoLevelPie' ? r * 0.55 : r, a, b, inner)} fill={i === 0 ? fill : 'currentColor'} opacity={1 - i * 0.28} />)}
          {visual === 'twoLevelPie' ? slices.map(([a, b], i) => <path key={`o${a}`} d={arc(cx, cy, r, a, b, r * 0.68)} fill="currentColor" opacity={0.75 - i * 0.2} />) : null}
          {visual === 'donut' && f.activeShape ? <path d={arc(cx, cy, r + 1.8, slices[0][0], slices[0][1], r + 0.8)} fill="currentColor" /> : null}
          {f.pieLabel && f.pieLabel !== 'none' ? <g fill="currentColor" opacity={0.7}><rect x={27} y={4} width={4} height={1.4} /><rect x={1} y={16} width={4} height={1.4} /></g> : null}
        </>
      );
      break;
    }
    case 'gauge': {
      const needle = f.gaugeStyle === 'needle';
      body = (
        <>
          {needle
            ? [[200, 127], [127, 53], [53, -20]].map(([a, b], i) => <path key={a} d={arc(16, 16, 13, a, b, 8)} fill="currentColor" opacity={0.35 + i * 0.3} />)
            : (
              <>
                <path d={arc(16, 16, 13, 200, -20, 8)} fill="currentColor" opacity={0.2} />
                <path d={arc(16, 16, 13, 200, 70, 8)} fill="currentColor" />
              </>
            )}
          {needle ? <><line x1={16} y1={16} x2={22} y2={7} stroke="currentColor" strokeWidth={1.4} strokeLinecap="round" /><circle cx={16} cy={16} r={1.6} fill="currentColor" /></> : null}
        </>
      );
      break;
    }
    case 'radar':
      body = (
        <>
          <polygon points="16,2 26,9 22,21 10,21 6,9" fill="none" stroke="currentColor" strokeOpacity={0.35} strokeWidth={0.8} />
          <polygon points="16,5 23,10 19,17 12,19 9,10" fill="currentColor" opacity={0.45} stroke="currentColor" strokeWidth={1} />
          {f.radarMax ? <polygon points="16,7 20,11 18,15 13,16 11,11" fill="currentColor" opacity={0.7} /> : null}
        </>
      );
      break;
    case 'radialBar':
      body = <>{[10, 7.5, 5].map((r, i) => <path key={r} d={arc(16, 12, r, 90, 90 - (300 - i * 80), r - 1.8)} fill="currentColor" opacity={1 - i * 0.25} />)}</>;
      break;
    case 'windRose':
      body = <>{[0, 45, 90, 135, 180, 225, 270, 315].map((a, i) => <path key={a} d={arc(16, 12, [10, 6, 8, 5, 9, 4, 7, 6][i], a + 19, a - 19)} fill="currentColor" opacity={i % 2 ? 0.5 : 0.95} />)}</>;
      break;
    case 'treemap': {
      const g = f.treemapGap && f.treemapGap > 3 ? 1.4 : 0.6;
      body = (
        <>
          {[[2, 2, 16, 20], [18, 2, 12, 11], [18, 13, 6, 9], [24, 13, 6, 9]].map(([x, y, w, h], i) => (
            <rect key={`${x}${y}`} x={x + g} y={y + g} width={w - 2 * g} height={h - 2 * g} rx={1} fill="currentColor" opacity={1 - i * 0.2} />
          ))}
          {f.labels ? <rect x={4} y={4} width={7} height={1.6} fill="var(--card, transparent)" /> : null}
        </>
      );
      break;
    }
    case 'sunburst':
      body = (
        <>
          {[[90, -60], [-60, -170], [-170, -270]].map(([a, b], i) => <path key={a} d={arc(16, 12, 6, a, b, 2.5)} fill="currentColor" opacity={1 - i * 0.25} />)}
          {[[90, 20], [20, -60], [-60, -120], [-120, -170], [-170, -270]].map(([a, b], i) => <path key={`o${a}`} d={arc(16, 12, 11, a, b, 7)} fill="currentColor" opacity={0.75 - (i % 3) * 0.2} />)}
        </>
      );
      break;
    case 'funnel':
      body = <>{[[3, 29], [6, 26], [9, 23], [12, 20]].map(([a, b], i) => <rect key={a} x={a} y={3 + i * 5} width={b - a} height={4} rx={0.8} fill="currentColor" opacity={1 - i * 0.2} />)}</>;
      break;
    case 'card': {
      const ys = [16, 13, 15, 10, 12, 7];
      body = (
        <>
          <text x={16} y={10} textAnchor="middle" fontSize={8} fontWeight={700} fill="currentColor">123</text>
          {f.trendStyle === 'bar'
            ? ys.map((y, i) => <rect key={i} x={4 + i * 4.2} y={y + 3} width={3} height={BASE - y - 2} fill="currentColor" opacity={0.7} />)
            : <path d={f.trendStyle === 'line' ? path(ys.map((y) => y + 3), 'monotone') : `${path(ys.map((y) => y + 3), 'monotone')}L29,22L3,22Z`} fill={f.trendStyle === 'line' ? 'none' : 'currentColor'} fillOpacity={0.3} stroke="currentColor" strokeWidth={1.2} />}
        </>
      );
      break;
    }
    case 'filledMap': {
      // A few regions, shaded by value.
      body = (
        <>
          <path d="M3,6 L11,3 L15,7 L12,12 L5,12 Z" fill="currentColor" opacity={0.9} />
          <path d="M15,7 L23,4 L29,9 L24,14 L12,12 Z" fill="currentColor" opacity={0.5} />
          <path d="M5,12 L12,12 L24,14 L21,21 L8,20 Z" fill="currentColor" opacity={0.25} />
          <path d="M3,6 L11,3 L15,7 L23,4 L29,9 L24,14 L21,21 L8,20 L5,12 Z" fill="none" stroke="currentColor" strokeWidth={0.6} strokeOpacity={0.6} />
        </>
      );
      break;
    }
    case 'pointMap': {
      // Bubbles over a faint map.
      body = (
        <>
          <path d="M2,8 C8,4 12,10 18,6 S28,4 30,8 L30,20 C24,22 18,18 12,21 S4,20 2,19 Z" fill="currentColor" opacity={0.12} />
          <circle cx={9} cy={11} r={3.2} fill="currentColor" opacity={0.85} />
          <circle cx={19} cy={9} r={2} fill="currentColor" opacity={0.85} />
          <circle cx={23} cy={16} r={4} fill="currentColor" opacity={0.6} />
          <circle cx={13} cy={17} r={1.5} fill="currentColor" opacity={0.85} />
        </>
      );
      break;
    }
    case 'table':
      body = (
        <>
          <rect x={3} y={3} width={26} height={4} rx={1} fill="currentColor" opacity={0.8} />
          {[9, 14, 19].map((y) => <rect key={y} x={3} y={y} width={26} height={3} rx={0.6} fill="currentColor" opacity={0.3} />)}
        </>
      );
      break;
    default:
      body = null;
  }

  return (
    <svg viewBox={`0 0 ${W} ${H}`} width={W} height={H} aria-hidden="true" className="tw:overflow-visible">
      {defs.length ? <defs>{defs}</defs> : null}
      {body}
      {extras}
    </svg>
  );
}
