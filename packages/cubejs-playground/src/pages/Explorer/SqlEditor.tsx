// The SQL runner's editor: a textarea with autocomplete of the tables and
// columns the user may read, the keywords and the allowed functions.
// Ctrl+Space opens the list, ↑/↓ move, Enter or Tab take, Esc closes;
// Ctrl+Enter runs the statement.

import { useLayoutEffect, useRef, useState } from 'react';

import { cn } from '@/lib/utils';

import {
  apply, complete, Completion, CompletionKind, Completions,
} from './sqlComplete';
import type { SqlTable } from './sqlRunner';

type Props = {
  value: string;
  onChange: (sql: string) => void;
  onRun: () => void;
  tables: SqlTable[];
  dialect?: string;
  placeholder?: string;
};

const BADGE: Record<CompletionKind, string> = {
  table: 'T',
  column: 'C',
  function: 'ƒ',
  keyword: 'K',
};

// The styles a mirror needs to lay the text out as the textarea does.
const MIRRORED = [
  'boxSizing', 'width', 'borderTopWidth', 'borderRightWidth', 'borderBottomWidth', 'borderLeftWidth',
  'paddingTop', 'paddingRight', 'paddingBottom', 'paddingLeft', 'fontFamily', 'fontSize',
  'fontWeight', 'fontStyle', 'letterSpacing', 'lineHeight', 'textTransform', 'wordSpacing',
  'tabSize', 'whiteSpace', 'wordWrap', 'wordBreak',
] as const;

/** Where the caret at `position` is drawn, inside the textarea. */
function caretAt(textarea: HTMLTextAreaElement, position: number): { top: number; left: number; height: number } {
  const style = window.getComputedStyle(textarea);
  const mirror = document.createElement('div');
  for (const name of MIRRORED) {
    (mirror.style as any)[name] = style[name as any];
  }
  mirror.style.position = 'absolute';
  mirror.style.visibility = 'hidden';
  mirror.style.whiteSpace = 'pre-wrap';
  mirror.style.overflow = 'hidden';
  mirror.textContent = textarea.value.slice(0, position);
  const marker = document.createElement('span');
  marker.textContent = '\u200b';
  mirror.appendChild(marker);
  document.body.appendChild(mirror);
  const height = parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.4;
  const at = {
    top: marker.offsetTop - textarea.scrollTop,
    left: marker.offsetLeft - textarea.scrollLeft,
    height,
  };
  document.body.removeChild(mirror);
  return at;
}

export function SqlEditor({
  value, onChange, onRun, tables, dialect, placeholder,
}: Props) {
  const area = useRef<HTMLTextAreaElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const [open, setOpen] = useState<Completions | null>(null);
  const [active, setActive] = useState(0);
  const [place, setPlace] = useState({ top: 0, left: 0 });
  // the caret to put back once React has written the new text
  const caret = useRef<number | null>(null);

  useLayoutEffect(() => {
    if (caret.current != null && area.current) {
      area.current.setSelectionRange(caret.current, caret.current);
      caret.current = null;
    }
  });

  useLayoutEffect(() => {
    list.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.scrollIntoView?.({ block: 'nearest' });
  }, [active, open]);

  const suggest = (text: string, position: number, explicit = false) => {
    const found = complete(text, position, tables, dialect, explicit);
    if (!found || !area.current) {
      setOpen(null);
      return;
    }
    const at = caretAt(area.current, found.from);
    setPlace({ top: at.top + at.height + 2, left: at.left });
    setOpen(found);
    setActive(0);
  };

  const take = (item: Completion) => {
    if (!open) {
      return;
    }
    const next = apply(value, open, item);
    caret.current = next.caret;
    onChange(next.sql);
    setOpen(null);
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      setOpen(null);
      onRun();
      return;
    }
    if (e.key === ' ' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      const target = e.currentTarget;
      suggest(target.value, target.selectionStart, true);
      return;
    }
    if (!open) {
      return;
    }
    const count = open.items.length;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setActive((a) => (a + 1) % count);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setActive((a) => (a - 1 + count) % count);
    } else if (e.key === 'Enter' || e.key === 'Tab') {
      e.preventDefault();
      take(open.items[active]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      setOpen(null);
    }
  };

  return (
    <div className="tw:relative">
      <textarea
        ref={area}
        aria-label="SQL"
        aria-autocomplete="list"
        aria-expanded={!!open}
        aria-controls="sql-completions"
        spellCheck={false}
        value={value}
        placeholder={placeholder}
        onChange={(e) => {
          onChange(e.target.value);
          suggest(e.target.value, e.target.selectionStart);
        }}
        onKeyDown={onKeyDown}
        onClick={() => setOpen(null)}
        onBlur={() => setOpen(null)}
        onScroll={() => setOpen(null)}
        className={cn(
          'tw:flex tw:min-h-40 tw:w-full tw:resize-y tw:rounded-md tw:border tw:border-input tw:bg-transparent tw:px-3 tw:py-2',
          'tw:font-mono tw:text-sm tw:shadow-xs tw:outline-none tw:placeholder:text-muted-foreground',
          'tw:focus-visible:border-ring tw:focus-visible:ring-[3px] tw:focus-visible:ring-ring/50 tw:dark:bg-input/30',
        )}
      />
      {open ? (
        <ul
          ref={list}
          id="sql-completions"
          role="listbox"
          data-testid="sql-completions"
          style={{ top: place.top, left: Math.max(0, place.left) }}
          className="tw:absolute tw:z-50 tw:m-0 tw:max-h-64 tw:w-80 tw:max-w-full tw:list-none tw:overflow-auto tw:rounded-md tw:border tw:border-border tw:bg-popover tw:p-1 tw:text-popover-foreground tw:shadow-md"
        >
          {open.items.map((item, i) => (
            <li
              key={`${item.kind}:${item.insert}:${item.detail ?? ''}`}
              role="option"
              aria-selected={i === active}
              // keep the focus in the textarea
              onMouseDown={(e) => {
                e.preventDefault();
                take(item);
              }}
              onMouseEnter={() => setActive(i)}
              className={cn(
                'tw:flex tw:cursor-pointer tw:items-center tw:gap-2 tw:rounded tw:px-2 tw:py-1 tw:text-xs',
                i === active ? 'tw:bg-accent tw:text-accent-foreground' : '',
              )}
            >
              <span
                aria-hidden
                className="tw:flex tw:size-4 tw:shrink-0 tw:items-center tw:justify-center tw:rounded tw:bg-muted tw:font-mono tw:text-[10px] tw:text-muted-foreground"
              >
                {BADGE[item.kind]}
              </span>
              <span className="tw:truncate tw:font-mono">{item.label}</span>
              {item.detail ? (
                <span className="tw:ml-auto tw:truncate tw:pl-2 tw:text-muted-foreground">{item.detail}</span>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

export default SqlEditor;
