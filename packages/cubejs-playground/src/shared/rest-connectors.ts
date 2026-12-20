// The REST catalog's connectors (SaaS, audit logs, streams): one form each,
// made from the catalog the server reads (cubedriver's
// files/rest/connectors.json, copied here as rest-connectors.json).
import catalog from './rest-connectors.json';

export type RestSetting = { key: string; title: string; secret?: boolean; optional?: boolean; default?: string };
export type RestConnector = {
  id: string;
  title: string;
  category: string;
  color: string;
  mono: string;
  docs: string;
  settings: RestSetting[];
  special?: string;
};

export const REST_CONNECTORS: RestConnector[] = catalog as unknown as RestConnector[];

// The brand logos (img/db/rest/<id>.svg), by connector id.
const BRAND_LOGOS: Record<string, string> = Object.fromEntries(
  Object.entries(import.meta.glob<string>('../img/db/rest/*.svg', { eager: true, query: '?url', import: 'default' }))
    .map(([path, url]) => [path.replace(/^.*\/(.*)\.svg$/, '$1'), url])
);

// A connector's brand logo, or a monogram on its colour where there is none.
export function connectorLogo(id: string, color: string, mono: string): string {
  return BRAND_LOGOS[id] ?? monogramLogo(color, mono);
}

// The variable of a connector's setting, as the server reads it.
export function restEnvVar(id: string, key: string): string {
  const up = (s: string) => s.replace(/[^A-Za-z0-9]/g, '_').toUpperCase();
  return `CUBEJS_DB_${up(id)}_${up(key)}`;
}

// A monogram logo on the brand's colour, as an SVG data URI.
export function monogramLogo(color: string, mono: string): string {
  const size = mono.length > 2 ? 20 : 26;
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" role="img" aria-label="${mono}">` +
    `<rect x="2" y="2" width="60" height="60" rx="12" fill="${color}"/>` +
    `<text x="32" y="${32 + size * 0.36}" text-anchor="middle" font-family="Arial, Helvetica, sans-serif" font-weight="700" ` +
    `font-size="${size}" fill="${readableOn(color)}">${mono}</text></svg>`;
  return `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
}

// White on a dark colour, near-black on a light one.
export function readableOn(color: string): string {
  const n = parseInt(color.slice(1), 16);
  const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  const luminance = (0.299 * r + 0.587 * g + 0.114 * b) / 255;
  return luminance > 0.62 ? '#111111' : '#FFFFFF';
}

function fieldTitle(s: RestSetting): string {
  if (s.default !== undefined && !s.title.includes(s.default)) {
    return `${s.title} (default ${s.default})`;
  }
  return s.optional ? `${s.title} (optional)` : s.title;
}

const COMMON = (id: string) => [
  { env: restEnvVar(id, 'max_rows'), title: 'Rows read per table (100000)' },
  { env: restEnvVar(id, 'refresh_minutes'), title: 'Minutes between reads (60)' },
  { env: restEnvVar(id, 'days'), title: 'Days of logs and events read (30)' },
];

const READ_ONLY =
  ' Read-only: nothing is written to the service. Each table is read again every refresh period and kept as a file DuckDB reads.';

// The wizard's groups (env-vars-db-map) of the REST connectors.
export function restConnectorGroups() {
  return REST_CONNECTORS.map((c) => ({
    databases: [{ title: c.title, driver: c.id, logo: connectorLogo(c.id, c.color, c.mono), instructions: c.docs + READ_ONLY }],
    settings: [...c.settings.map((s) => ({ env: restEnvVar(c.id, s.key), title: fieldTitle(s) })), ...COMMON(c.id)],
  }));
}

// The drivers of a catalog category, in the catalog's order.
export function restDrivers(category: string): string[] {
  return REST_CONNECTORS.filter((c) => c.category === category).map((c) => c.id);
}
