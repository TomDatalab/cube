import { describe, expect, it } from 'vitest';

import {
  contrast, DASHBOARD_COLORS, DASHBOARD_PALETTES, readableColor, readablePalette,
} from '../QueryBuilderV2/utils/chart-colors';
import { PG_DARK, PG_LIGHT } from '../theme/dark-tokens';

const SURFACES = { light: PG_LIGHT['--pg-surface'], dark: PG_DARK['--pg-surface'] };

describe('chart colors on the theme surfaces', () => {
  it.each(Object.entries(SURFACES))('every palette color stands out on the %s cards (3:1)', (_mode, surface) => {
    Object.values(DASHBOARD_PALETTES).forEach((p) => {
      readablePalette(p, surface).forEach((c) => expect(contrast(c, surface)).toBeGreaterThanOrEqual(3));
    });
    Object.values(DASHBOARD_COLORS).forEach((c) => expect(contrast(readableColor(c, surface), surface)).toBeGreaterThanOrEqual(3));
  });

  it('keeps a color that already stands out, and the hue of one it moves', () => {
    expect(readableColor('#19bfad', SURFACES.dark)).toBe('#19bfad');
    const blue = readableColor('#2f5597', SURFACES.dark);
    expect(blue).not.toBe('#2f5597');
    // Lighter, still blue.
    const [r, g, b] = [1, 3, 5].map((i) => parseInt(blue.slice(i, i + 2), 16));
    expect(b).toBeGreaterThan(r);
    expect(b).toBeGreaterThan(g);
  });

  it('the mono palette is no longer near-black grays on dark', () => {
    // 3:1 on the card already; also clear of the page under the cards, the darkest surface.
    readablePalette(DASHBOARD_PALETTES.mono, SURFACES.dark).forEach((c) => expect(contrast(c, PG_DARK['--pg-bg'])).toBeGreaterThan(3));
  });
});
