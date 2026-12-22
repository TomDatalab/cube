// The kinds of workspace objects the Data Explorer lists in the same tree of workspaces and
// folders: dashboards and forms. A kind says what its items are called, how they look, how a new
// one starts, how an XML export comes back, and which editor opens one.

import { ComponentType, createContext } from 'react';

import { DashboardEditor } from './DashboardEditor';
import { OBJECT_TYPE, serialize } from './dashboards';
import { DashboardGlyph, FormGlyph } from './fileIcons';
import { FormEditor } from './FormEditor';
import { emptyForm, FORM_TYPE, parseFormXml, serializeForm } from './forms';
import { parseDashboardXml } from './xml';

export const DASHBOARDS_PATH = '/explorer/dashboards';
export const FORMS_PATH = '/explorer/forms';

export type EditorProps = {
  basePath: string;
  id: string;
  onDeleted?: () => void;
  onSaved?: (d: { id: string; workspaceId: string; name: string }) => void;
};

export type ObjectKind = {
  // The object type in the objects API.
  type: string;
  // The page's route; an item opens at `${path}/${id}`.
  path: string;
  noun: string;
  Noun: string;
  plural: string;
  Plural: string;
  // After "No <plural> yet:", for someone who can create them.
  emptyHint: string;
  // Real thumbnails in the icon views (dashboards: their charts).
  thumbnails: boolean;
  Glyph: ComponentType<{ size: number }>;
  Editor: ComponentType<EditorProps>;
  emptyContent: () => string;
  // An exported XML as the name and content of a new object, what was read and what was not.
  importXml: (text: string) => { name: string; content: string; summary: string; warnings: string[] };
};

export const DASHBOARD_KIND: ObjectKind = {
  type: OBJECT_TYPE,
  path: DASHBOARDS_PATH,
  noun: 'dashboard',
  Noun: 'Dashboard',
  plural: 'dashboards',
  Plural: 'Dashboards',
  emptyHint: 'a dashboard lays out visuals of this workspace\'s cubes',
  thumbnails: true,
  Glyph: DashboardGlyph,
  Editor: DashboardEditor,
  emptyContent: () => serialize([]),
  importXml: (text) => {
    const parsed = parseDashboardXml(text);
    return {
      name: parsed.name,
      content: serialize(parsed.charts, parsed.settings),
      summary: `${parsed.charts.length} visual(s)`,
      warnings: parsed.warnings,
    };
  },
};

export const FORM_KIND: ObjectKind = {
  type: FORM_TYPE,
  path: FORMS_PATH,
  noun: 'form',
  Noun: 'Form',
  plural: 'forms',
  Plural: 'Forms',
  emptyHint: 'a form captures data into a table of one of the organization\'s connections',
  thumbnails: false,
  Glyph: FormGlyph,
  Editor: FormEditor,
  emptyContent: () => serializeForm(emptyForm()),
  importXml: (text) => {
    const parsed = parseFormXml(text);
    return {
      name: parsed.name,
      content: serializeForm(parsed.content),
      summary: `${parsed.content.items.length} item(s)`,
      warnings: parsed.warnings,
    };
  },
};

export const KindContext = createContext<ObjectKind>(DASHBOARD_KIND);
