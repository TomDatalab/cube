import { describe, expect, it } from 'vitest';

import { isSecretSetting } from '../shared/secret-setting';

describe('secret settings', () => {
  it('masks passwords, keys, tokens and credentials', () => {
    for (const env of [
      'CUBEJS_DB_PASS',
      'CUBEJS_AWS_SECRET',
      'CUBEJS_DB_GA4_CREDENTIALS',
      'CUBEJS_DB_BQ_CREDENTIALS',
      'CUBEJS_DB_SNOWFLAKE_PRIVATE_KEY',
      'CUBEJS_DB_YOUTUBE_API_KEY',
      'CUBEJS_DB_YOUTUBE_REFRESH_TOKEN',
      'CUBEJS_DB_YOUTUBE_CLIENT_SECRET',
    ]) {
      expect(isSecretSetting(env), env).toBe(true);
    }
  });

  it('shows the other settings', () => {
    for (const env of [
      'CUBEJS_DB_HOST',
      'CUBEJS_DB_USER',
      'CUBEJS_DB_GA4_PROPERTY_ID',
      'CUBEJS_DB_GA4_DAYS',
      'CUBEJS_DB_BQ_KEY_FILE',
    ]) {
      expect(isSecretSetting(env), env).toBe(false);
    }
  });
});
