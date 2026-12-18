/** What the frame's services carry along when they are fetched after the first draw. */
import { expect, it } from 'vitest';

import { entryGraph } from '../../build/module-graph';

it('does not carry the settings editor, its registry or the guide texts into the frame services, which a first draw fetches in the first seconds', async () => {
  const graph = await entryGraph('src/shell/FrameServices.tsx');
  // A walk's player, the dialog of a setting named by an address and the panel of the Ports view each bring them when first drawn.
  for (const heavy of ['features/settings/Editor.tsx', 'features/settings/SettingRow.tsx', 'generated/settings-registry.ts', 'help/localized.ts', 'help/guidance.ts', 'features/ports/Ports.tsx']) {
    expect(graph.modules.has(heavy), heavy).toBe(false);
  }
}, 60_000);
