// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';

import { pipelineFromXml, pipelineToXml } from '../pages/Pipelines/xml';
import { TEMPLATES } from '../pages/Pipelines/templates';

describe('pipelines as XML', () => {
  const definition = TEMPLATES.find((t) => t.id === 'dat-h5')!.build();
  definition.parameters = [{ name: 'day', default: '2026-01-01' }];
  definition.settings.threads = 4;
  definition.nodes[0].config.options.fixedWidths = [{ name: 'a', start: 1, width: 3 }];
  definition.nodes[0].config.options.empty = {};
  definition.nodes[0].config.note = null;
  definition.nodes[0].config.text = 'a < b & "c"';

  const pipeline = {
    id: '0190e1c2-0000-7000-8000-000000000001',
    name: 'Readings <DAT>',
    description: 'From DAT to H5',
    version: 3,
    definition,
    schedule: { kind: 'daily' as const, at: '02:00', days: [1, 2], enabled: true },
  };

  it('writes the elements of the contract', () => {
    const xml = pipelineToXml(pipeline);
    expect(xml.startsWith('<?xml version="1.0" encoding="UTF-8"?>')).toBe(true);
    expect(xml).toContain('<pipeline xmlns="urn:cube:pipeline:1" id="0190e1c2-0000-7000-8000-000000000001" name="Readings &lt;DAT&gt;" mode="batch" version="3">');
    expect(xml).toContain('<property name="threads" type="number">4</property>');
    expect(xml).toContain('<parameter name="day" default="2026-01-01"/>');
    expect(xml).toMatch(/<component id="n1" type="source.storage" name="DAT readings" x="\d+" y="\d+">/);
    expect(xml).toContain('<property name="delimiter">|</property>');
    expect(xml).toContain('<property name="fixedWidths" type="list">');
    expect(xml).toContain('<link id="e1" from="n1" fromPort="out" to="n2" toPort="in"/>');
    expect(xml).toContain('<schedule kind="daily" at="02:00" days="1,2" enabled="true"/>');
    expect(xml).toContain('a &lt; b &amp; "c"');
  });

  it('reads back what it wrote, without loss', () => {
    const back = pipelineFromXml(pipelineToXml(pipeline));
    expect(back.name).toBe(pipeline.name);
    expect(back.description).toBe(pipeline.description);
    expect(back.definition).toEqual(definition);
    expect(back.schedule).toEqual(pipeline.schedule);
  });

  it('reads objects written without a type, as the contract shows them', () => {
    const xml = `<?xml version="1.0"?>
<pipeline xmlns="urn:cube:pipeline:1" name="P" mode="streaming">
  <components>
    <component id="n1" type="stream.kafka" name="K" x="1" y="2">
      <property name="options"><property name="delimiter">|</property></property>
      <property name="columns" type="list"><item>a</item><item type="number">2</item></property>
    </component>
  </components>
  <links/>
</pipeline>`;
    const back = pipelineFromXml(xml);
    expect(back.definition.mode).toBe('streaming');
    expect(back.definition.nodes[0]).toEqual({
      id: 'n1', type: 'stream.kafka', name: 'K', position: { x: 1, y: 2 }, config: { options: { delimiter: '|' }, columns: ['a', 2] },
    });
  });

  it('refuses what is not a pipeline', () => {
    expect(() => pipelineFromXml('<dashboard/>')).toThrow('Not a pipeline export');
    expect(() => pipelineFromXml('<pipeline')).toThrow();
  });
});
