import { describe, expect, it } from 'vitest';

import { programCommands } from '@/features/composer/programCommands';
import { readSlash, slashWord, type SlashCommand } from '@/features/composer/SlashMenu';
import type { Thread } from '@/generated/api-types';

const own: SlashCommand[] = [{ name: 'model', about: '', off: null, run: () => null }];
const thread = (commands: unknown): Thread => ({ binding: commands === null ? { program_commands: undefined } : { program_commands: commands } }) as unknown as Thread;

describe('the program\'s commands in the slash list', () => {
  it('has no group before the thread\'s first session', () => {
    expect(programCommands(thread(null), own)).toEqual({ commands: [], known: false });
  });

  it('lists each command as an entry that puts its name and a space into the box, leaving out one Orch has by that name', () => {
    const { commands, known } = programCommands(thread({ program: 'Claude Code', total: 3, commands: [{ name: '/compact', description: 'Shorten' }, { name: '/Model' }, { name: '/code-review', kind: 'skill' }] }), own);
    expect(known).toBe(true);
    expect(commands.map((command) => command.name)).toEqual(['compact', 'code-review']);
    expect(commands[0]?.about).toBe('Shorten');
    expect(commands[1]?.program).toEqual({ name: 'Claude Code', fill: '/code-review ' });
  });

  it('reads names with hyphens and digits as typed commands, and any word after a slash as the word', () => {
    expect(readSlash('/code-review')).toEqual({ name: 'code-review', argument: '', typing: true });
    expect(readSlash('/code-review the diff')?.typing).toBe(false);
    expect(slashWord('/nonsense words')).toBe('nonsense');
    expect(slashWord('/etc/hosts is wrong')).toBe('etc/hosts');
    expect(slashWord('hello /x')).toBeNull();
    expect(slashWord('/')).toBeNull();
  });
});
