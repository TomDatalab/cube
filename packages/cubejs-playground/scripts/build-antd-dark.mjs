// Generates public/antd.dark.min.css from antd's dark theme with the Playground's dark palette,
// and public/antd.developer.min.css with the developer one (variables-developer.js).
// Run with `yarn build:antd-dark`; the output is committed.
import { createRequire } from 'module';
import { readFileSync, writeFileSync } from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';

const require = createRequire(import.meta.url);
const less = require('less');
const THEMES = [
  ['antd.dark.min.css', require('../variables-dark.js').VARIABLES],
  ['antd.developer.min.css', require('../variables-developer.js').VARIABLES],
];

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const antdDir = path.dirname(require.resolve('antd/package.json'));
const entry = path.join(antdDir, 'dist/antd.dark.less');

// the light sheet embeds the same font import
const fontImport = '@import url("https://fonts.googleapis.com/css2?family=Inter:wght@400;500;700&display=swap&css");';

for (const [name, VARIABLES] of THEMES) {
  const { css } = await less.render(readFileSync(entry, 'utf8'), {
    filename: entry,
    paths: [path.join(antdDir, 'dist'), path.join(antdDir, 'lib/style')],
    javascriptEnabled: true,
    compress: true,
    modifyVars: { ...VARIABLES },
  });
  const output = fontImport + css;

  writeFileSync(path.join(root, 'public', name), output);
  console.log(`${name} written (${output.length} bytes)`);
}
