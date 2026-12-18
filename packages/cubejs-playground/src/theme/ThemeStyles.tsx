import { createGlobalStyle } from 'styled-components';

import { DARK_CSS, LIGHT_CSS } from './dark-tokens';
import { DEVELOPER_CSS } from './developer-tokens';

// the colors of every theme the antd sheets do not cover; the dark ones apply
// under html[data-theme="dark"], the developer ones on top of them under
// html[data-variant="developer"], both set by src/shared/theme.ts
const ThemeStyles = createGlobalStyle`
  ${LIGHT_CSS}
  ${DARK_CSS}
  ${DEVELOPER_CSS}
`;

export default ThemeStyles;
