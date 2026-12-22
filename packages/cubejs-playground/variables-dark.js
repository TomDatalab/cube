const colors = {
  pink: '255, 125, 160',
  purple: '123, 177, 244', // the SofiaDB blue, lightened for the dark theme: #7bb1f4
  'purple-03': '40, 101, 201',
  'purple-04': '37, 84, 160',
  text: '178, 180, 182',
  'dark-01': '237, 238, 239',
  'dark-02': '212, 214, 216',
  'dark-03': '178, 180, 182',
  'dark-04': '128, 130, 133',
  'dark-05': '58, 58, 59',
  light: '32, 32, 33',
  green: '81, 192, 122',
  yellow: '255, 200, 60',
  gray: '23, 23, 24',
};

function color(name, opacity = 1) {
  return `rgba(${colors[name]}, ${opacity})`;
}

const VARIABLES = {
  'active-bg': color('purple', 0.1),
  'primary-bg': color('purple', 0.1),
  'primary-1': color('purple', 0.9),
  'primary-2': color('purple', 0.8),
  'primary-3': color('purple', 0.7),
  'primary-4': color('purple', 0.6),
  'primary-5': color('purple', 0.5),
  'primary-6': color('purple', 0.4),
  'primary-7': color('purple', 0.3),
  'primary-8': color('purple', 0.2),
  'primary-9': color('purple', 0.1),
  'primary-10': color('purple', 0),
  'light-5': color('light', 0.5),
  'remove-btn-bg': color('purple', 0.1),
  'remove-btn-hover-bg': color('purple', 0.2),
  'primary-color': '#7bb1f4',

  'success-bg-color': color('green', 0.1),
  'success-color': color('green', 0.9),
  'warning-bg-color': color('yellow', 0.1),
  'warning-color': color('yellow', 0.9),

  'pink-8': color('pink', 0.2),
  'pink-9': color('pink', 0.1),

  'heading-color': '#edeeef',
  'link-color': color('purple'),
  'info-color': color('purple'),
  'layout-body-background': '#070708',
  'layout-header-background': '#171718',
  'menu-highlight-color': color('dark-01'),
  'item-hover-bg': color('light'),
  'layout-header-height': '48px',

  'font-family':
    'Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", "Avenir Next", Roboto, Oxygen-Sans, Ubuntu, Cantarell, "Helvetica Neue", sans-serif',
  'menu-item-font-size': '15px',
  'btn-primary-shadow': 'none',
  'btn-text-shadow': 'none',
  'modal-body-padding': '32px',
  'form-item-margin-bottom': '23px',

  'disabled-color': color('dark-01', 0.25),
  'disabled-bg': color('dark-05', 0.2),

  // menu
  'menu-item-active-bg': color('light'),

  'font-size-base': '14px',
  'border-radius-base': '4px',
  'padding-lg': '16px',
};

Object.keys(colors).forEach((name) => {
  VARIABLES[`${name}-color`] = color(name);
});

// the loop above derives `text-color` and friends from the palette, pin the antd ones
Object.assign(VARIABLES, {
  'body-background': '#070708',
  'component-background': '#171718',
  'popover-background': '#202021',
  'border-color-base': '#3a3a3b',
  'border-color-split': '#3a3a3b',
  'text-color': '#edeeef',
  'text-color-secondary': '#b2b4b6',
  'heading-color': '#edeeef',
  'primary-color': '#7bb1f4',
  'layout-header-background': '#171718',

  // dark.less maps the info alert to @primary-1, a saturated purple here
  'alert-info-bg-color': 'rgba(123, 177, 244, 0.12)',
  'alert-info-border-color': 'rgba(123, 177, 244, 0.35)',

  // greys dark.less hardcodes, moved onto the SofiaDB design system's dark greys
  'table-header-bg': '#202021',
  'table-row-hover-bg': '#202021',
  'table-header-sort-bg': '#202021',
  'table-header-filter-active-bg': '#3a3a3b',
  'table-header-sort-active-bg': '#3a3a3b',
  'table-fixed-header-sort-active-bg': '#3a3a3b',
  'table-expanded-row-bg': '#171718',
  'popover-customize-border-color': '#3a3a3b',
  'tooltip-bg': '#202021',
  'transfer-item-hover-bg': '#202021',
  'slider-rail-background-color': '#3a3a3b',
  'card-skeleton-bg': '#202021',
  'picker-basic-cell-disabled-bg': '#202021',
  'layout-trigger-background': '#171718',
});

const LESS_VARIABLES = {};
const CSS_PROPERTIES = {};

Object.keys(VARIABLES).forEach((key) => {
  LESS_VARIABLES[`@${key}`] = VARIABLES[key];
});

Object.keys(VARIABLES).forEach((key) => {
  CSS_PROPERTIES[`--${key}`] = VARIABLES[key];
});

module.exports = {
  VARIABLES,
  LESS_VARIABLES,
  CSS_PROPERTIES,
};
