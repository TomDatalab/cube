import { cn } from '@/lib/utils';

// The tabs on a chart's edge: shortcuts into the Data pane and the
// Visualizations pane's Build and Format tabs.
export const EARS = ['data', 'build', 'format'] as const;
export type Ear = (typeof EARS)[number];

export const EAR_LABELS: Record<Ear, string> = {
  data: 'Data',
  build: 'Build',
  format: 'Format',
};

/** The ears on a chart's right edge; the open one sticks out. */
export function EarTabs({ open, onOpen, className }: { open: Ear | null; onOpen: (ear: Ear) => void; className?: string }) {
  return (
    <div role="tablist" aria-orientation="vertical" aria-label="Chart settings" className={cn('tw:flex tw:flex-col tw:gap-1', className)}>
      {EARS.map((ear) => (
        <button
          key={ear}
          type="button"
          role="tab"
          aria-selected={open === ear}
          data-testid={`ear-${ear}`}
          onClick={(e) => {
            e.stopPropagation();
            onOpen(ear);
          }}
          className={cn(
            'tw:cursor-pointer tw:rounded-r-md tw:border tw:border-l-0 tw:border-border tw:px-1 tw:py-2 tw:text-[10px] tw:font-semibold tw:uppercase tw:tracking-wide tw:shadow-sm tw:transition-transform',
            'tw:[writing-mode:vertical-rl]',
            open === ear
              ? 'tw:translate-x-0.5 tw:bg-primary tw:text-primary-foreground'
              : 'tw:bg-card tw:text-muted-foreground tw:hover:translate-x-0.5 tw:hover:text-foreground'
          )}
        >
          {EAR_LABELS[ear]}
        </button>
      ))}
    </div>
  );
}
