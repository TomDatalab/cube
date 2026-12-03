// Text boxes and images on the canvas: logos, titles, notes.

import { useEffect, useRef, useState } from 'react';
import { ImageIcon } from 'lucide-react';

import { cn } from '@/lib/utils';

import { ChartSpec, defaultElement, ElementSpec, MAX_IMAGE_BYTES, parseDataUrl } from './dashboards';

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

const TONE = { foreground: 'tw:text-foreground', muted: 'tw:text-muted-foreground', primary: 'tw:text-primary' } as const;
const VALIGN = { top: 'tw:justify-start', middle: 'tw:justify-center', bottom: 'tw:justify-end' } as const;

type Props = {
  chart: ChartSpec;
  readOnly: boolean;
  onChange: (chart: ChartSpec) => void;
  onError?: (message: string) => void;
};

function TextElement({ chart, readOnly, onChange }: Props) {
  const e = chart.element ?? defaultElement();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(e.text);
  const ref = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    if (editing) ref.current?.focus();
  }, [editing]);
  const style = {
    fontSize: e.fontSize,
    fontWeight: e.bold ? 700 : 400,
    fontStyle: e.italic ? 'italic' : 'normal',
    textAlign: e.align,
  } as const;
  const done = () => {
    setEditing(false);
    if (draft !== e.text) onChange({ ...chart, element: { ...e, text: draft } });
  };
  return (
    <div
      className={cn('tw:flex tw:h-full tw:flex-col tw:overflow-hidden tw:rounded-lg tw:px-2', VALIGN[e.valign], e.background && 'tw:bg-muted')}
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
          {e.text || (readOnly ? '' : 'Double-click to write')}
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
