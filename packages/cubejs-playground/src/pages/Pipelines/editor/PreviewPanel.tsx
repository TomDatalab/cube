// The bottom panel: the first rows the selected component puts out, with
// their types, the row count and how long it took. Only what feeds the
// component runs.

import { ChevronDown, ChevronUp, RefreshCw } from 'lucide-react';

import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import {
  Table, TableBody, TableCell, TableHead, TableHeader, TableRow,
} from '@/components/ui/table';
import { Spinner } from '@/components/kit';

import { formatCount } from '../status';
import type { PipelineNode } from '../types';
import type { PreviewState } from './usePreview';

const cell = (v: unknown) => {
  if (v == null) {
    return 'null';
  }
  if (typeof v === 'object') {
    return JSON.stringify(v);
  }
  return String(v);
};

export function PreviewPanel({
  node, preview, open, onToggle, sinkNote, rowless,
}: {
  node: PipelineNode | null;
  preview: PreviewState;
  open: boolean;
  onToggle: () => void;
  // A destination: what it receives (its input) is shown.
  sinkNote?: boolean;
  // A container or a notification: it has no rows to show.
  rowless?: boolean;
}) {
  const { data, error, loading } = preview;
  return (
    <section className="tw:flex tw:min-h-0 tw:flex-col tw:border-t tw:bg-card" style={{ height: open ? 260 : 36 }} aria-label="Data preview" data-testid="pipeline-preview">
      <div className="tw:flex tw:h-9 tw:shrink-0 tw:items-center tw:gap-3 tw:px-3 tw:text-sm">
        <button type="button" className="tw:flex tw:cursor-pointer tw:items-center tw:gap-1 tw:bg-transparent tw:font-medium tw:text-foreground" onClick={onToggle} aria-expanded={open}>
          {open ? <ChevronDown className="tw:size-4" /> : <ChevronUp className="tw:size-4" />}
          Data preview
        </button>
        {node ? <span className="tw:truncate tw:text-muted-foreground">{`${node.name}${sinkNote ? ' (what it receives)' : ''}`}</span> : null}
        {open && data ? (
          <span className="tw:ml-auto tw:text-xs tw:tabular-nums tw:text-muted-foreground" data-testid="pipeline-preview-stats">
            {`${formatCount(data.rows.length)} shown`}
            {data.rowCount != null ? ` of ${formatCount(data.rowCount)} rows` : ''}
            {` · ${data.columns.length} columns · ${data.elapsedMs} ms`}
          </span>
        ) : null}
        {open && node ? (
          <Button size="icon-xs" variant="ghost" className={data ? '' : 'tw:ml-auto'} aria-label="Refresh the preview" onClick={preview.refresh} disabled={loading}>
            {loading ? <Spinner className="tw:size-3" /> : <RefreshCw />}
          </Button>
        ) : null}
      </div>
      {open ? (
        <div className="tw:min-h-0 tw:flex-1 tw:overflow-auto tw:px-3 tw:pb-2">
          {!node ? <p className="tw:text-sm tw:text-muted-foreground">Select a component to see its rows.</p> : null}
          {node && rowless ? (
            <p className="tw:text-sm tw:text-muted-foreground" data-testid="pipeline-preview-rowless">
              {`${node.name} has no rows: it runs once what is linked to its "after" port is done.`}
            </p>
          ) : null}
          {node && !rowless && error ? <Alert variant="destructive"><AlertDescription>{error}</AlertDescription></Alert> : null}
          {node && !rowless && !error && !data && loading ? <p className="tw:flex tw:items-center tw:gap-2 tw:text-sm tw:text-muted-foreground"><Spinner /> Running what feeds it…</p> : null}
          {node && !rowless && data ? (
            data.columns.length ? (
              <Table data-testid="pipeline-preview-table">
                <TableHeader>
                  <TableRow>
                    <TableHead className="tw:w-12 tw:text-right tw:font-mono tw:text-muted-foreground">#</TableHead>
                    {data.columns.map((c) => (
                      <TableHead key={c.name} className="tw:font-mono">
                        {c.name}
                        <span className="tw:ml-1 tw:text-[10px] tw:font-normal tw:text-muted-foreground">{c.type}</span>
                      </TableHead>
                    ))}
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {data.rows.map((row, i) => (
                    // eslint-disable-next-line react/no-array-index-key
                    <TableRow key={i}>
                      <TableCell className="tw:w-12 tw:text-right tw:font-mono tw:text-xs tw:text-muted-foreground">{i + 1}</TableCell>
                      {row.map((v, j) => (
                        // eslint-disable-next-line react/no-array-index-key
                        <TableCell key={j} className={`tw:max-w-64 tw:truncate tw:font-mono tw:text-xs ${v == null ? 'tw:text-muted-foreground' : ''}`}>{cell(v)}</TableCell>
                      ))}
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            ) : <p className="tw:text-sm tw:text-muted-foreground">No columns.</p>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
