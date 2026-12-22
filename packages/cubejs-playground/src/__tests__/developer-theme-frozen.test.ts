import { readFileSync } from 'fs';
import { join } from 'path';
import { describe, expect, it } from 'vitest';

import { DARK, DARK_CSS } from '../theme/dark-tokens';
import { DEVELOPER, DEVELOPER_CSS } from '../theme/developer-tokens';

// The variables the Developer theme applies, by where they apply (the page, body, the
// ui-kit root, the query builder): the dark theme's, then its own over them.
function effective(): Record<string, Record<string, string>> {
  const out: Record<string, Record<string, string>> = {};
  const blocks = (css: string, root: string) => [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map(([, sel, body]) => ({
    places: sel.split(',').map((s) => s.trim()).filter((s) => s.startsWith(root)).map((s) => s.slice(root.length).trim() || ':root'),
    decls: [...body.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)].map(([, k, v]) => [k, v.trim()] as const),
  }));
  for (const { places, decls } of [...blocks(DARK_CSS, DARK).filter((b) => b.places.every((p) => !p.startsWith('['))), ...blocks(DEVELOPER_CSS, DEVELOPER)]) {
    for (const place of places) {
      if (place.startsWith('[data-variant')) continue;
      out[place] = { ...out[place], ...Object.fromEntries(decls) };
    }
  }
  return out;
}

// Taken before the light and dark themes moved to the SofiaDB design system (2026-12-22).
const SNAPSHOT = join(__dirname, 'fixtures', 'developer-theme.json');

describe('the Developer theme', () => {
  it('keeps every color it shows when the light and dark themes change', () => {
    expect(effective()).toEqual(JSON.parse(readFileSync(SNAPSHOT, 'utf8')));
  });
});
