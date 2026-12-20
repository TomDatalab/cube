import { Check, Layers, Save } from 'lucide-react';

import { cn } from '@/lib/utils';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';

import { Basemap, BASEMAP_OPTIONS } from './basemaps';

// A layer of the menu: the map's own data (no group) or one laid over the
// basemap (its group), which has an opacity while on.
export type Overlay = {
  key: string; label: string; visible: boolean; group?: string; opacity?: number;
};

type Props = {
  basemap: Basemap;
  onBasemap: (basemap: Basemap) => void;
  overlays: Overlay[];
  onOverlay: (key: string, visible: boolean) => void;
  onOpacity?: (key: string, opacity: number) => void;
  // Keeps the basemap and the layers as the chart's own; absent where the
  // chart cannot be changed.
  onSave?: () => void;
};

const row = 'tw:flex tw:w-full tw:items-center tw:gap-2 tw:rounded-sm tw:border-0 tw:bg-transparent tw:px-2 tw:py-1.5 tw:text-left tw:text-xs tw:text-popover-foreground tw:hover:bg-accent tw:cursor-pointer';
const heading = 'tw:px-2 tw:pb-1 tw:pt-1.5 tw:text-[11px] tw:font-medium tw:uppercase tw:tracking-wide tw:text-muted-foreground';

function Box({ on }: { on: boolean }) {
  return (
    <span
      aria-hidden
      className={cn(
        'tw:grid tw:size-3.5 tw:shrink-0 tw:place-items-center tw:rounded-[3px] tw:border',
        on ? 'tw:border-primary tw:bg-primary tw:text-primary-foreground' : 'tw:border-input',
      )}
    >
      {on ? <Check className="tw:size-2.5" /> : null}
    </span>
  );
}

// The layers button on a dashboard map: its basemap, its data layers and the
// layers laid over the basemap (several blend, each at its opacity), for
// whoever looks at it; "Save" keeps them as the chart's.
export function MapLayerSwitcher({
  basemap, onBasemap, overlays, onOverlay, onOpacity, onSave,
}: Props) {
  const groups: { name: string; items: Overlay[] }[] = [];
  overlays.forEach((o) => {
    const name = o.group ?? 'Data';
    let g = groups.find((x) => x.name === name);
    if (!g) {
      g = { name, items: [] };
      groups.push(g);
    }
    g.items.push(o);
  });

  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          data-testid="map-layers"
          aria-label="Map layers"
          title="Map layers"
          className="tw:grid tw:size-[29px] tw:place-items-center tw:rounded-md tw:border tw:border-border tw:bg-popover/95 tw:text-popover-foreground tw:shadow-sm tw:transition-colors tw:hover:bg-accent tw:data-[state=open]:bg-accent"
        >
          <Layers className="tw:size-4" />
        </button>
      </PopoverTrigger>
      <PopoverContent align="end" side="bottom" className="tw:flex tw:max-h-[min(70vh,560px)] tw:w-64 tw:flex-col tw:p-0">
        <div className="tw:min-h-0 tw:flex-1 tw:overflow-y-auto tw:p-1">
          <div className={heading}>Basemap</div>
          <div role="radiogroup" aria-label="Basemap">
            {BASEMAP_OPTIONS.map((b) => (
              <button
                key={b.key}
                type="button"
                role="radio"
                aria-checked={b.key === basemap}
                data-testid={`map-basemap-${b.key}`}
                className={cn(row, b.key === basemap && 'tw:font-medium')}
                onClick={() => onBasemap(b.key)}
              >
                <Check aria-hidden className={cn('tw:size-3.5 tw:shrink-0 tw:text-primary', b.key === basemap ? 'tw:opacity-100' : 'tw:opacity-0')} />
                {b.label}
              </button>
            ))}
          </div>
          {groups.map((g) => (
            <div key={g.name} role="group" aria-label={g.name}>
              <div className="tw:mx-1 tw:my-1 tw:h-px tw:bg-border" />
              <div className={heading}>{g.name}</div>
              {g.items.map((o) => (
                <div key={o.key}>
                  <button
                    type="button"
                    role="checkbox"
                    aria-checked={o.visible}
                    data-testid={`map-overlay-${o.key}`}
                    className={row}
                    onClick={() => onOverlay(o.key, !o.visible)}
                  >
                    <Box on={o.visible} />
                    <span className="tw:flex-1">{o.label}</span>
                  </button>
                  {o.visible && o.opacity !== undefined && onOpacity ? (
                    <label className="tw:flex tw:items-center tw:gap-2 tw:pb-1.5 tw:pl-7 tw:pr-2 tw:text-[11px] tw:text-muted-foreground">
                      <input
                        type="range"
                        min={10}
                        max={100}
                        step={5}
                        value={Math.round(o.opacity * 100)}
                        aria-label={`${o.label} opacity`}
                        data-testid={`map-opacity-${o.key}`}
                        className="tw:h-1 tw:flex-1 tw:cursor-pointer tw:accent-primary"
                        onChange={(e) => onOpacity(o.key, Number(e.target.value) / 100)}
                      />
                      <span className="tw:w-8 tw:text-right tw:tabular-nums">{`${Math.round(o.opacity * 100)}%`}</span>
                    </label>
                  ) : null}
                </div>
              ))}
            </div>
          ))}
        </div>
        {onSave ? (
          <div className="tw:border-t tw:border-border tw:p-1">
            <button
              type="button"
              data-testid="map-layers-save"
              className={cn(row, 'tw:justify-center tw:font-medium tw:text-primary')}
              onClick={onSave}
            >
              <Save className="tw:size-3.5" />
              Save as the map&apos;s default
            </button>
          </div>
        ) : null}
      </PopoverContent>
    </Popover>
  );
}
