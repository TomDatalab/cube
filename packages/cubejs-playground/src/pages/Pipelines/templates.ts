// Ready-made pipelines a new one can start from. Each is a real definition:
// the user fills in what only they know (files, connections, topics).

import { componentOf } from './catalog';
import { autoLayout, newDefinition } from './graph';
import type { NodeConfig, PipelineDefinition, PipelineMode } from './types';

export type Template = {
  id: string;
  label: string;
  description: string;
  mode: PipelineMode;
  build: () => PipelineDefinition;
};

type Step = { id: string; type: string; name?: string; config?: NodeConfig };
type Wire = [string, string] | [string, string, string, string];

function chain(mode: PipelineMode, steps: Step[], wires: Wire[]): PipelineDefinition {
  const def = newDefinition(mode);
  def.nodes = steps.map((s) => {
    const spec = componentOf(s.type)!;
    return {
      id: s.id, type: s.type, name: s.name ?? spec.label, position: { x: 0, y: 0 }, config: { ...spec.defaults(), ...(s.config ?? {}) },
    };
  });
  def.edges = wires.map((w, i) => ({
    id: `e${i + 1}`, from: w[0], fromPort: w.length === 4 ? w[2] : 'out', to: w[1], toPort: w.length === 4 ? w[3] : 'in',
  }));
  return autoLayout(def);
}

export const TEMPLATES: Template[] = [
  {
    id: 'csv-parquet',
    label: 'CSV → Parquet',
    description: 'Read CSV files, fix the types and write compressed Parquet.',
    mode: 'batch',
    build: () => chain('batch', [
      { id: 'n1', type: 'source.storage', name: 'CSV files', config: { path: 'public/raw/*.csv', format: 'csv', options: { header: true, delimiter: '' } } },
      { id: 'n2', type: 'transform.convert', name: 'Fix types' },
      { id: 'n3', type: 'sink.storage', name: 'Parquet', config: { folder: 'public/lake', fileName: '{pipeline}-{date}', format: 'parquet', compression: 'zstd' } },
    ], [['n1', 'n2'], ['n2', 'n3']]),
  },
  {
    id: 'dat-h5',
    label: 'DAT → HDF5',
    description: 'Read delimited DAT readings, keep valid rows and write an HDF5 file.',
    mode: 'batch',
    build: () => chain('batch', [
      { id: 'n1', type: 'source.storage', name: 'DAT readings', config: { path: 'public/raw/readings.dat', format: 'dat', options: { header: true, delimiter: '|' } } },
      {
        id: 'n2',
        type: 'transform.quality',
        name: 'Valid readings',
        config: { rules: [{ column: 'value', check: 'not_null' }], action: 'drop' },
      },
      { id: 'n3', type: 'sink.storage', name: 'HDF5', config: { folder: 'public/h5', fileName: 'readings-{date}', format: 'h5', options: { dataset: '/readings' } } },
    ], [['n1', 'n2'], ['n2', 'n3']]),
  },
  {
    id: 'database-lake',
    label: 'Database → Data lake',
    description: 'Copy a table of a connection into Parquet files of the Storage.',
    mode: 'batch',
    build: () => chain('batch', [
      { id: 'n1', type: 'source.connection', name: 'Table' },
      { id: 'n2', type: 'sink.storage', name: 'Lake', config: { folder: 'public/lake', fileName: '{pipeline}/{date}', format: 'parquet' } },
    ], [['n1', 'n2']]),
  },
  {
    id: 'daily-aggregate',
    label: 'Daily aggregate',
    description: 'Sum a measure per day and load the totals into a table.',
    mode: 'batch',
    build: () => chain('batch', [
      { id: 'n1', type: 'source.connection', name: 'Facts' },
      {
        id: 'n2',
        type: 'transform.aggregate',
        name: 'Per day',
        config: { groupBy: [], timeBucket: { column: 'created_at', interval: '1 day' }, measures: [{ column: 'amount', fn: 'sum', as: 'total' }, { column: '', fn: 'count', as: 'rows' }] },
      },
      { id: 'n3', type: 'transform.sort', name: 'By day', config: { keys: [{ column: 'created_at', desc: false, nullsFirst: false }] } },
      { id: 'n4', type: 'sink.connection', name: 'Daily totals', config: { table: 'daily_totals', mode: 'replace' } },
    ], [['n1', 'n2'], ['n2', 'n3'], ['n3', 'n4']]),
  },
  {
    id: 'kafka-parquet',
    label: 'Kafka → Parquet windows',
    description: 'Consume a topic and write one Parquet file per window.',
    mode: 'streaming',
    build: () => chain('streaming', [
      { id: 'n1', type: 'stream.kafka', name: 'Topic' },
      { id: 'n2', type: 'sink.storage', name: 'Windows', config: { folder: 'public/stream', fileName: '{pipeline}-{window}', format: 'parquet', mode: 'new' } },
    ], [['n1', 'n2']]),
  },
  {
    id: 'websocket-table',
    label: 'WebSocket → table',
    description: 'Trades from a market WebSocket, averaged every 10 seconds into a table.',
    mode: 'streaming',
    build: () => chain('streaming', [
      {
        id: 'n1',
        type: 'stream.websocket',
        name: 'BTC trades',
        config: { url: 'wss://stream.binance.com:9443/ws/btcusdt@trade', subscribe: '', recordPath: '', format: 'json' },
      },
      {
        id: 'n2',
        type: 'transform.derive',
        name: 'Price and time',
        config: { columns: [{ name: 'price', expression: 'CAST(p AS DOUBLE)' }, { name: 'quantity', expression: 'CAST(q AS DOUBLE)' }, { name: 'traded_at', expression: 'to_timestamp(T / 1000)' }] },
      },
      {
        id: 'n3',
        type: 'stream.window',
        name: '10 seconds',
        config: {
          timeColumn: 'traded_at',
          size: '10 seconds',
          groupBy: [],
          measures: [{ column: 'price', fn: 'avg', as: 'avg_price' }, { column: 'quantity', fn: 'sum', as: 'volume' }, { column: '', fn: 'count', as: 'trades' }],
        },
      },
      { id: 'n4', type: 'sink.connection', name: 'Prices', config: { table: 'btc_prices', mode: 'create' } },
    ], [['n1', 'n2'], ['n2', 'n3'], ['n3', 'n4']]),
  },
  {
    id: 'sensor-simulation',
    label: 'Sensor simulation',
    description: 'Simulated sensors, averaged per window and written as NDJSON files.',
    mode: 'streaming',
    build: () => chain('streaming', [
      { id: 'n1', type: 'stream.generator', name: 'Sensors' },
      {
        id: 'n2',
        type: 'stream.window',
        name: 'Per sensor',
        config: { timeColumn: 'at', size: '10 seconds', groupBy: ['sensor'], measures: [{ column: 'temperature', fn: 'avg', as: 'temperature' }] },
      },
      { id: 'n3', type: 'sink.storage', name: 'Readings', config: { folder: 'public/stream', fileName: 'sensors-{window}', format: 'ndjson', mode: 'new' } },
    ], [['n1', 'n2'], ['n2', 'n3']]),
  },
];
