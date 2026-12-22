// How runs and their nodes are shown: status colours (theme tokens), badges,
// durations, counts and times.

import {
  Ban, CircleCheck, CircleDashed, CircleMinus, CircleX, Clock, Loader2,
} from 'lucide-react';
import type { LucideIcon } from 'lucide-react';

import { cn } from '@/lib/utils';

import type { NodeRunStatus, RunStageStats, RunStatus } from './types';

type AnyStatus = RunStatus | NodeRunStatus;

export const STATUS_LOOK: Record<AnyStatus, { label: string; color: string; icon: LucideIcon; spin?: boolean }> = {
  queued: { label: 'Queued', color: 'var(--muted-foreground)', icon: Clock },
  pending: { label: 'Pending', color: 'var(--muted-foreground)', icon: CircleDashed },
  running: {
    label: 'Running', color: 'var(--primary)', icon: Loader2, spin: true,
  },
  succeeded: { label: 'Succeeded', color: 'var(--model-green)', icon: CircleCheck },
  failed: { label: 'Failed', color: 'var(--destructive)', icon: CircleX },
  cancelled: { label: 'Cancelled', color: 'var(--model-amber)', icon: Ban },
  skipped: { label: 'Skipped', color: 'var(--model-slate)', icon: CircleMinus },
};

export const RUN_STATUSES: RunStatus[] = ['queued', 'running', 'succeeded', 'failed', 'cancelled'];

export function StatusIcon({ status, className }: { status: AnyStatus; className?: string }) {
  const look = STATUS_LOOK[status] ?? STATUS_LOOK.pending;
  const Icon = look.icon;
  return (
    <Icon
      aria-label={look.label}
      className={cn('tw:size-4 tw:shrink-0', look.spin ? 'tw:animate-spin' : null, className)}
      style={{ color: look.color }}
    />
  );
}

export function StatusBadge({ status, className }: { status: AnyStatus; className?: string }) {
  const look = STATUS_LOOK[status] ?? STATUS_LOOK.pending;
  return (
    <span
      data-status={status}
      className={cn('tw:inline-flex tw:items-center tw:gap-1 tw:rounded-full tw:border tw:px-2 tw:py-0.5 tw:text-xs tw:font-medium', className)}
      style={{ borderColor: look.color, color: look.color }}
    >
      <StatusIcon status={status} className="tw:size-3" />
      {look.label}
    </span>
  );
}

/** 850 ms, 12.4 s, 3 min 05 s, 2 h 04 min. */
export function formatDuration(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms)) {
    return '—';
  }
  if (ms < 1000) {
    return `${Math.round(ms)} ms`;
  }
  const s = ms / 1000;
  if (s < 60) {
    return `${s.toFixed(1)} s`;
  }
  const m = Math.floor(s / 60);
  if (m < 60) {
    return `${m} min ${String(Math.round(s % 60)).padStart(2, '0')} s`;
  }
  return `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, '0')} min`;
}

export function runDuration(run: { startedAt: string | null; finishedAt: string | null }, now = Date.now()): number | null {
  if (!run.startedAt) {
    return null;
  }
  const end = run.finishedAt ? Date.parse(run.finishedAt) : now;
  return Math.max(0, end - Date.parse(run.startedAt));
}

export const formatCount = (n: number | null | undefined) => (n == null ? '—' : n.toLocaleString('en-US'));

export function formatBytes(n: number | null | undefined): string {
  if (n == null) {
    return '—';
  }
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${i ? v.toFixed(1) : v} ${units[i]}`;
}

export function formatWhen(iso: string | null | undefined): string {
  if (!iso) {
    return '—';
  }
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) {
    return '—';
  }
  return d.toLocaleString('en-US', {
    month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', second: '2-digit',
  });
}

export const TRIGGER_LABELS = { manual: 'Manual', api: 'API', schedule: 'Schedule' } as const;

export type StageLoad = { stage: 'read' | 'transform' | 'write'; label: string; ms: number; busy: number };

/**
 * How busy each stage kept the run: its time over the run's duration times the
 * partitions that ran at the same time (100%: it alone kept every lane busy).
 * The busiest one is where to look first.
 */
export function stageLoads(stats: RunStageStats | null | undefined, durationMs: number | null): StageLoad[] {
  const s = stats?.stages;
  if (!s) return [];
  const lanes = Math.max(1, stats?.partitions?.parallel ?? 1);
  const wall = Math.max(1, durationMs ?? 0) * lanes;
  const row = (stage: StageLoad['stage'], label: string, ms: number): StageLoad => ({
    stage, label, ms, busy: Math.min(100, Math.round((ms / wall) * 1000) / 10),
  });
  return [row('read', 'Read', s.readMs), row('transform', 'Transform', s.transformMs), row('write', 'Write', s.writeMs)];
}
