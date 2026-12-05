// Text boxes and images on the canvas: logos, titles, notes.

import { CSSProperties, useEffect, useRef, useState } from 'react';
import { ImageIcon } from 'lucide-react';

import { cn } from '@/lib/utils';

import { TEXT_SHADOW } from '../../QueryBuilderV2/utils/chart-colors';

import { useTextValues } from './ChartView';
import {
  ChartSpec, defaultElement, ElementSpec, fillText, MAX_IMAGE_BYTES, parseDataUrl, textFields,
} from './dashboards';
import type { CubeMeta } from './meta';

/** The image file as a data URL, or the reason it cannot go in a dashboard. */
export function readImage(file: File): Promise<{ src: string; name: string; mime: string }> {
  return new Promise((resolve, reject) => {
    if (!/^image\/(png|jpeg|gif|webp|svg\+xml)$/.test(file.type)) {
      reject(new Error('Use a PNG, JPEG, GIF, WebP or SVG image'));
      return;
    }
    if (file.size > MAX_IMAGE_BYTES) {
      reject(new Error(`The image is over ${MAX_IMAGE_BYTES / 1024 / 1024} MB; use a smaller one`));
      return;
    }
    const reader = new FileReader();
    reader.onerror = () => reject(new Error('Could not read the image'));
    reader.onload = () => {
      const src = String(reader.result);
      const parsed = parseDataUrl(src);
      if (!parsed) reject(new Error('Could not read the image'));
      else resolve({ src, name: file.name, mime: parsed.mime });
    };
    reader.readAsDataURL(file);
  });
}

// The fonts as stacks of what the system has.
export const FONT_STACKS = {
  sans: '',
  serif: 'Georgia, "Times New Roman", Times, serif',
  mono: 'ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace',
  condensed: '"Roboto Condensed", "Arial Narrow", "Liberation Sans Narrow", sans-serif',
  rounded: 'ui-rounded, "SF Pro Rounded", Nunito, "Varela Round", "Comfortaa", sans-serif',
} as const;
const SPACING_EM = { tight: '-0.02em', normal: '', wide: '0.06em', wider: '0.14em' } as const;
const CASE = { none: '', upper: 'uppercase', lower: 'lowercase', capitalize: 'capitalize' } as const;

/** A text box's look as a style. */
export function textStyle(e: ReturnType<typeof defaultElement>): CSSProperties {
  const decoration = [e.underline && 'underline', e.strike && 'line-through'].filter(Boolean).join(' ');
  return {
    fontSize: e.fontSize,
    fontWeight: e.bold ? 700 : 400,
    fontStyle: e.italic ? 'italic' : 'normal',
    textAlign: e.align,
    // Lines as tall as the letters: the page's line height is fixed, and cut big text.
    lineHeight: e.lineHeight,
    ...(FONT_STACKS[e.font] ? { fontFamily: FONT_STACKS[e.font] } : {}),
    ...(e.font === 'condensed' ? { fontStretch: 'condensed' } : {}),
    ...(e.color ? { color: e.color } : {}),
    ...(decoration ? { textDecoration: decoration } : {}),
    ...(CASE[e.case] ? { textTransform: CASE[e.case] as CSSProperties['textTransform'] } : {}),
    ...(SPACING_EM[e.spacing] ? { letterSpacing: SPACING_EM[e.spacing] } : {}),
    ...(e.shadow ? { textShadow: TEXT_SHADOW } : {}),
  };
}

const TONE = { foreground: 'tw:text-foreground', muted: 'tw:text-muted-foreground', primary: 'tw:text-primary' } as const;
// `safe`: a text taller than its box starts at the top instead of being cut above.
const VALIGN = { top: 'flex-start', middle: 'safe center', bottom: 'safe flex-end' } as const;

type Props = {
  chart: ChartSpec;
  readOnly: boolean;
  onChange: (chart: ChartSpec) => void;
  onError?: (message: string) => void;
  // Where a text box's fields are read from.
  basePath?: string;
  workspaceId?: string;
  cubes?: CubeMeta[] | null;
};

// A ticker's speed (px a second), and ms per typed character, by speed.
const TICKER_PX = { slow: 40, normal: 80, fast: 160 } as const;
const TYPE_MS = { slow: 120, normal: 60, fast: 25 } as const;
const EFFECT_S = { slow: 2.4, normal: 1.4, fast: 0.7 } as const;

/** A ticker's run: in at one edge of a `box` px wide box, out past the other once the `text`
 * px of text are gone, at a steady speed whatever the box's size. */
export function tickerRun(box: number, text: number, speed: keyof typeof TICKER_PX, direction: 'left' | 'right') {
  const way = Math.max(box + text, 1);
  const seconds = way / TICKER_PX[speed];
  return direction === 'right' ? { from: -text, to: box, seconds } : { from: box, to: -text, seconds };
}

/** The text crossing its box, measured: when the box is resized the run starts again at its edge. */
function Ticker({ text, speed, direction }: { text: string; speed: keyof typeof TICKER_PX; direction: 'left' | 'right' }) {
  const box = useRef<HTMLSpanElement>(null);
  const line = useRef<HTMLSpanElement>(null);
  const [size, setSize] = useState({ box: 0, text: 0 });
  useEffect(() => {
    const measure = () => {
      const next = { box: box.current?.clientWidth ?? 0, text: line.current?.scrollWidth ?? 0 };
      setSize((s) => (s.box === next.box && s.text === next.text ? s : next));
    };
    measure();
    if (typeof ResizeObserver === 'undefined' || !box.current) return undefined;
    const ro = new ResizeObserver(measure);
    ro.observe(box.current);
    if (line.current) ro.observe(line.current);
    return () => ro.disconnect();
  }, [text]);
  const run = tickerRun(size.box, size.text, speed, direction);
  return (
    <span ref={box} className="tw:block tw:overflow-hidden tw:whitespace-nowrap" data-testid="text-ticker" style={{ textAlign: 'left' }}>
      <span
        ref={line}
        // A new size restarts the run, at the box's edge.
        key={`${size.box}x${size.text}`}
        className="dashboard-ticker"
        style={{
          '--ticker-from': `${run.from}px`,
          '--ticker-to': `${run.to}px`,
          animationDuration: `${run.seconds}s`,
        } as CSSProperties}
      >
        {text}
      </span>
    </span>
  );
}

/** The text typed out a character at a time, then again after a pause. */
function Typewriter({ text, ms }: { text: string; ms: number }) {
  const [n, setN] = useState(0);
  useEffect(() => {
    setN(0);
    let i = 0;
    let timer: ReturnType<typeof setTimeout>;
    const step = () => {
      i = i >= text.length + 20 ? 0 : i + 1;
      setN(Math.min(i, text.length));
      timer = setTimeout(step, ms);
    };
    timer = setTimeout(step, ms);
    return () => clearTimeout(timer);
  }, [text, ms]);
  return (
    <>
      {text.slice(0, n)}
      <span className="dashboard-caret" aria-hidden="true">|</span>
    </>
  );
}

/** The text with its effect: a ticker, typing, or a CSS animation. */
export function EffectText({ e, style }: { e: ReturnType<typeof defaultElement>; style: CSSProperties }) {
  const reduce = typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
  if (reduce || e.effect === 'none' || !e.text) return <>{e.text}</>;
  // One line: the lines joined by a bullet (none for blank lines at the ends).
  if (e.effect === 'ticker') return <Ticker text={e.text.trim().split(/\n+/).join('  •  ')} speed={e.speed} direction={e.direction} />;
  if (e.effect === 'typewriter') return <span aria-label={e.text}><Typewriter text={e.text} ms={TYPE_MS[e.speed]} /></span>;
  return (
    <span className={`dashboard-fx-${e.effect}`} style={{ ...style, animationDuration: `${EFFECT_S[e.speed]}s` }} data-testid={`text-${e.effect}`}>
      {e.text}
    </span>
  );
}

function TextElement({
  chart, readOnly, onChange, basePath = '', workspaceId = '', cubes = null,
}: Props) {
  const e = chart.element ?? defaultElement();
  // Its fields ({Cube.member}) show their values; editing shows the text as written.
  const values = useTextValues(basePath, workspaceId, chart, cubes);
  const shown = textFields(e.text).length ? { ...e, text: fillText(e.text, values) } : e;
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(e.text);
  const ref = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    if (editing) ref.current?.focus();
  }, [editing]);
  const style = textStyle(e);
  const done = () => {
    setEditing(false);
    if (draft !== e.text) onChange({ ...chart, element: { ...e, text: draft } });
  };
  return (
    <div
      className={cn('tw:flex tw:h-full tw:flex-col tw:overflow-hidden tw:rounded-lg tw:px-2', e.background && !e.backgroundColor && 'tw:bg-muted')}
      style={{ justifyContent: VALIGN[e.valign], ...(e.background && e.backgroundColor ? { backgroundColor: e.backgroundColor } : {}) }}
      onDoubleClick={() => {
        if (readOnly) return;
        setDraft(e.text);
        setEditing(true);
      }}
      data-testid="element-text"
    >
      {editing ? (
        <textarea
          ref={ref}
          aria-label="Text"
          value={draft}
          onChange={(ev) => setDraft(ev.target.value)}
          onBlur={done}
          onKeyDown={(ev) => {
            if (ev.key === 'Escape') {
              setDraft(e.text);
              setEditing(false);
            }
          }}
          style={style}
          className={cn('tw:h-full tw:w-full tw:resize-none tw:bg-transparent tw:outline-none', TONE[e.tone])}
        />
      ) : (
        <div style={style} className={cn('tw:whitespace-pre-wrap tw:break-words', TONE[e.tone], !e.text && 'tw:text-muted-foreground')} title={readOnly ? undefined : 'Double-click to edit'}>
          {e.text ? <EffectText e={shown} style={{}} /> : (readOnly ? '' : 'Double-click to write')}
        </div>
      )}
    </div>
  );
}

function ImageElement({
  chart, readOnly, onChange, onError,
}: Props) {
  const e = chart.element ?? defaultElement();
  const input = useRef<HTMLInputElement>(null);
  const pick = async (file: File | undefined) => {
    if (!file) return;
    try {
      const image = await readImage(file);
      onChange({ ...chart, element: { ...e, image, alt: e.alt || file.name.replace(/\.[^.]+$/, '') } });
    } catch (err: any) {
      onError?.(err.message);
    }
  };
  if (!e.image) {
    return (
      <div className="tw:flex tw:h-full tw:flex-col tw:items-center tw:justify-center tw:gap-1 tw:rounded-lg tw:border tw:border-dashed tw:border-border tw:text-xs" data-testid="element-image-empty">
        <ImageIcon className="tw:size-6 tw:text-primary/70" />
        {readOnly ? 'No image' : (
          <>
            <button type="button" className="tw:cursor-pointer tw:text-primary tw:underline-offset-2 tw:hover:underline" onClick={() => input.current?.click()}>
              Choose an image
            </button>
            <span>or drop one here</span>
            <input
              ref={input}
              type="file"
              accept="image/png,image/jpeg,image/gif,image/webp,image/svg+xml"
              className="tw:hidden"
              data-testid="image-file"
              onChange={(ev) => pick(ev.target.files?.[0])}
            />
          </>
        )}
      </div>
    );
  }
  const img = (
    <img
      src={e.image.src}
      alt={e.alt}
      draggable={false}
      className="tw:h-full tw:w-full"
      style={{ objectFit: e.fit }}
      data-testid="element-image"
    />
  );
  return (
    <div
      className="tw:h-full tw:overflow-hidden tw:rounded-lg"
      onDragOver={(ev) => {
        if (!readOnly && ev.dataTransfer.types.includes('Files')) ev.preventDefault();
      }}
      onDrop={(ev) => {
        if (readOnly || !ev.dataTransfer.files.length) return;
        ev.preventDefault();
        ev.stopPropagation();
        pick(ev.dataTransfer.files[0]);
      }}
    >
      {e.link && readOnly ? <a href={e.link} target="_blank" rel="noopener noreferrer">{img}</a> : img}
    </div>
  );
}

export function ElementView(props: Props) {
  return props.chart.visual === 'image' ? <ImageElement {...props} /> : <TextElement {...props} />;
}

export type { ElementSpec };
