// The editor's toolbar: the name, the mode, saving, undo/redo, layout, the
// check, running (and stopping), and the dialogs (schedule, executions,
// settings, API) and XML export/import.

import { Link } from 'react-router-dom';
import {
  ArrowLeft, CalendarClock, CheckCheck, Download, Ellipsis, LayoutDashboard, ListChecks, Play, Puzzle, Redo2, Save, Settings2,
  Square, Undo2, Upload, Webhook,
} from 'lucide-react';

import { Button } from '@/components/ui/button';
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { Spinner } from '@/components/kit';
import { cn } from '@/lib/utils';

import { formatCount, StatusBadge } from '../status';
import type { PipelineMode, PipelineRun } from '../types';

export type ToolbarProps = {
  name: string;
  onRename: (name: string) => void;
  mode: PipelineMode;
  onMode: (mode: PipelineMode) => void;
  dirty: boolean;
  saving: boolean;
  onSave: () => void;
  canUndo: boolean;
  canRedo: boolean;
  onUndo: () => void;
  onRedo: () => void;
  onLayout: () => void;
  onValidate: () => void;
  validating: boolean;
  run: PipelineRun | null;
  starting: boolean;
  onRun: () => void;
  onStop: () => void;
  onSchedule: () => void;
  onExecutions: () => void;
  onSettings: () => void;
  onApi: () => void;
  onExport: () => void;
  onImport: () => void;
  scheduleLabel: string;
  // A custom component: it is not run or scheduled itself.
  component?: boolean;
  onSaveAsComponent?: () => void;
};

const label = 'tw:hidden tw:2xl:inline';

export function Toolbar(p: ToolbarProps) {
  const active = p.run && (p.run.status === 'queued' || p.run.status === 'running');
  return (
    <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-2 tw:border-b tw:bg-card tw:px-3 tw:py-2" data-testid="pipeline-toolbar">
      <Button asChild size="icon-sm" variant="ghost" aria-label="All pipelines">
        <Link to="/pipelines"><ArrowLeft /></Link>
      </Button>
      <Input
        aria-label="Pipeline name"
        value={p.name}
        onChange={(e) => p.onRename(e.target.value)}
        className="tw:h-8 tw:w-56 tw:font-semibold"
      />
      {p.component ? (
        <span className="tw:flex tw:items-center tw:gap-1 tw:rounded-full tw:border tw:px-2 tw:py-0.5 tw:text-xs tw:text-muted-foreground" data-testid="pipeline-component-badge">
          <Puzzle className="tw:size-3.5" />
          Component
        </span>
      ) : null}
      <div className={cn('tw:flex tw:rounded-md tw:border tw:p-0.5', p.component ? 'tw:hidden' : null)} role="radiogroup" aria-label="Mode">
        {(['batch', 'streaming'] as const).map((m) => (
          <button
            key={m}
            type="button"
            role="radio"
            aria-checked={p.mode === m}
            className={cn(
              'tw:cursor-pointer tw:rounded tw:px-2 tw:py-0.5 tw:text-xs tw:capitalize',
              p.mode === m ? 'tw:bg-primary tw:text-primary-foreground' : 'tw:bg-transparent tw:text-muted-foreground tw:hover:text-foreground',
            )}
            onClick={() => p.onMode(m)}
          >
            {m}
          </button>
        ))}
      </div>
      <div className="tw:mx-1 tw:h-6 tw:w-px tw:bg-border" />
      <Button size="sm" variant={p.dirty ? 'default' : 'outline'} onClick={p.onSave} disabled={p.saving || !p.dirty} title="Save (Ctrl+S)" data-testid="pipeline-save">
        {p.saving ? <Spinner className="tw:text-current" /> : <Save />}
        {p.dirty ? 'Save' : 'Saved'}
      </Button>
      <Button size="icon-sm" variant="ghost" onClick={p.onUndo} disabled={!p.canUndo} aria-label="Undo" title="Undo (Ctrl+Z)"><Undo2 /></Button>
      <Button size="icon-sm" variant="ghost" onClick={p.onRedo} disabled={!p.canRedo} aria-label="Redo" title="Redo (Ctrl+Shift+Z)"><Redo2 /></Button>
      <Button size="icon-sm" variant="ghost" onClick={p.onLayout} aria-label="Arrange" title="Arrange left to right"><LayoutDashboard /></Button>
      <div className="tw:mx-1 tw:h-6 tw:w-px tw:bg-border" />
      <Button size="sm" variant="outline" onClick={p.onValidate} disabled={p.validating} title="Check the pipeline">
        {p.validating ? <Spinner className="tw:text-current" /> : <CheckCheck />}
        <span className={label}>Validate</span>
      </Button>
      {p.component ? null : active ? (
        <Button size="sm" variant="destructive" onClick={p.onStop} data-testid="pipeline-stop">
          <Square />
          Stop
        </Button>
      ) : (
        <Button size="sm" onClick={p.onRun} disabled={p.starting} data-testid="pipeline-run">
          {p.starting ? <Spinner className="tw:text-current" /> : <Play />}
          Run
        </Button>
      )}
      {p.run ? (
        <Link to={`/pipelines/runs/${encodeURIComponent(p.run.id)}`} className="tw:flex tw:items-center tw:gap-2 tw:text-xs tw:no-underline" data-testid="pipeline-run-status">
          <StatusBadge status={p.run.status} />
          {p.run.rowsWritten != null ? <span className="tw:text-muted-foreground tw:tabular-nums">{`${formatCount(p.run.rowsWritten)} rows written`}</span> : null}
        </Link>
      ) : null}
      <div className="tw:ml-auto tw:flex tw:items-center tw:gap-1">
        {p.component ? null : (
          <>
            <Button size="sm" variant="ghost" onClick={p.onSchedule} title={p.scheduleLabel}>
              <CalendarClock />
              <span className={label}>Schedule</span>
            </Button>
            <Button size="sm" variant="ghost" onClick={p.onExecutions}>
              <ListChecks />
              <span className={label}>Executions</span>
            </Button>
            <Button size="sm" variant="ghost" onClick={p.onApi}>
              <Webhook />
              <span className={label}>API</span>
            </Button>
          </>
        )}
        <Button size="sm" variant="ghost" onClick={p.onSettings}>
          <Settings2 />
          <span className={label}>Settings</span>
        </Button>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button size="icon-sm" variant="ghost" aria-label="More"><Ellipsis /></Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuItem onSelect={p.onExport}>
              <Download />
              Export XML
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={p.onImport}>
              <Upload />
              Import XML…
            </DropdownMenuItem>
            {p.onSaveAsComponent && !p.component ? (
              <DropdownMenuItem onSelect={p.onSaveAsComponent} data-testid="pipeline-save-as-component">
                <Puzzle />
                Save as component…
              </DropdownMenuItem>
            ) : null}
            <DropdownMenuSeparator />
            <DropdownMenuItem asChild>
              <Link to="/pipelines/monitor">Open the monitor</Link>
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </div>
  );
}
