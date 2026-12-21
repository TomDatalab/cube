// The pipeline definition (version 1) and what the server answers about
// pipelines and their runs. The contract is docs/superpowers/specs/2026-12-21-data-pipelines-design.md.

export type PipelineMode = 'batch' | 'streaming';

export type NodeConfig = Record<string, any>;

export type PipelineNode = {
  id: string;
  type: string;
  name: string;
  // Relative to its container when it sits in one.
  position: { x: number; y: number };
  config: NodeConfig;
  // The container (`control.container`) it sits in.
  parent?: string;
};

export type PipelineEdge = {
  id: string;
  from: string;
  fromPort: string;
  to: string;
  toPort: string;
};

export type PipelineSettings = {
  threads: number;
  memoryLimitMb: number;
  timeoutSeconds: number;
  maxSourceRows: number;
  metrics: 'fast' | 'detailed';
  /** Runs the pipeline once per group of files of one file source. */
  partition?: PartitionSettings;
};

export type PartitionSettings = {
  source: string;
  filesPerPartition: number;
  parallel: number;
};

export type StreamingSettings = {
  windowSeconds: number;
  maxRuntimeMinutes: number;
  maxBufferedEvents: number;
};

export type PipelineParameter = { name: string; default: string };

export type PipelineDefinition = {
  version: 1;
  mode: PipelineMode;
  nodes: PipelineNode[];
  edges: PipelineEdge[];
  settings: PipelineSettings;
  streaming: StreamingSettings;
  parameters: PipelineParameter[];
};

export type ScheduleKind = 'interval' | 'daily' | 'weekly';

export type PipelineSchedule = {
  kind: ScheduleKind;
  everyMinutes?: number;
  at?: string;
  days?: number[];
  timezone?: string;
  enabled: boolean;
  // Set by the server: the user the scheduled runs run as, and the next one.
  user?: string | null;
  nextRunAt?: string | null;
};

export type RunStatus = 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled';
export type RunTrigger = 'manual' | 'api' | 'schedule';

export type RunSummary = {
  id: string;
  status: RunStatus;
  trigger: RunTrigger;
  startedAt: string | null;
  finishedAt: string | null;
};

export type PipelineKind = 'pipeline' | 'component';

export type Pipeline = {
  id: string;
  // `component`: a custom component, used as one node by other pipelines.
  kind?: PipelineKind;
  workspaceId?: string;
  name: string;
  description: string;
  mode: PipelineMode;
  definition: PipelineDefinition;
  version: number;
  schedule: PipelineSchedule | null;
  createdBy?: string | null;
  updatedBy?: string | null;
  createdAt: string;
  updatedAt: string;
  // The most recent runs, newest first (the list answers them).
  lastRuns?: RunSummary[];
};

export type NodeRunStatus = 'pending' | 'running' | 'succeeded' | 'failed' | 'skipped' | 'cancelled';

export type NodeRun = {
  status: NodeRunStatus;
  rows?: number | null;
  durationMs?: number | null;
  error?: string | null;
  // Streaming: events or windows seen so far.
  events?: number | null;
  windows?: number | null;
};

export type RunLog = { at: string; level: 'info' | 'warn' | 'error'; node?: string | null; message: string };

export type RunOutput = {
  node: string;
  kind: 'storage' | 'connection' | 'kafka';
  // Storage: the file written (folder path/name); connection: the table.
  path?: string | null;
  folderId?: string | null;
  name?: string | null;
  table?: string | null;
  connection?: string | null;
  rows?: number | null;
  bytes?: number | null;
};

export type PipelineRun = RunSummary & {
  pipelineId: string;
  pipelineName?: string;
  pipelineVersion: number;
  runBy: string | null;
  params: Record<string, string>;
  queuedAt: string;
  rowsRead: number | null;
  rowsWritten: number | null;
  bytesWritten: number | null;
  nodes: Record<string, NodeRun>;
  logs?: RunLog[];
  outputs?: RunOutput[];
  error: string | null;
  definition?: PipelineDefinition;
  // Streaming: events per second over the last window.
  eventsPerSecond?: number | null;
  mode?: PipelineMode;
  stats?: RunStageStats | null;
};

/** Time spent per stage, every partition added up, and the partitions. */
export type RunStageStats = {
  stages?: { readMs: number; transformMs: number; writeMs: number };
  partitions?: {
    total: number;
    done: number;
    failed: number;
    running: number;
    parallel: number;
    files: number;
    bytes: number;
  } | null;
};

export type RunStartAnswer = { runId: string; status: RunStatus; statusUrl: string; run?: PipelineRun };

export type RunStats = {
  days: number;
  total: number;
  byStatus: Partial<Record<RunStatus, number>>;
  successRate: number | null;
  rowsWritten: number;
  avgDurationMs: number | null;
  perDay: { day: string; byStatus: Partial<Record<RunStatus, number>> }[];
};

export type Problem = { node?: string | null; edge?: string | null; message: string };

export type PreviewAnswer = {
  columns: { name: string; type: string }[];
  rows: unknown[][];
  rowCount: number | null;
  elapsedMs: number;
  truncated?: boolean;
};

export type ComponentInfo = { type: string; category: string; label: string; inputs: string[]; outputs: string[] };
