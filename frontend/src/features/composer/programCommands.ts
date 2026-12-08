/** The program's own commands in the slash list.
 *
 * What the thread's program (Claude Code, say) listed when its session last opened comes with the thread's binding,
 * so the list costs no request. Each is an entry that puts `/name ` into the box: the message is sent as any other and
 * the program runs it. A command of the program that Orch has a command of the same name for is left out: Orch's own is
 * the one the box runs.
 */
import type { SlashCommand } from '@/features/composer/SlashMenu';
import type { Thread } from '@/generated/api-types';

/** The program's commands after Orch's own, and whether the thread has a list at all (none before its first session). */
export function programCommands(thread: Thread, own: readonly SlashCommand[]): { commands: SlashCommand[]; known: boolean } {
  const reported = thread.binding?.program_commands ?? null;
  if (reported === null) return { commands: [], known: false };
  const taken = new Set(own.map((command) => command.name.toLowerCase()));
  const commands: SlashCommand[] = [];
  for (const command of reported.commands) {
    const name = command.name.replace(/^\//, '');
    if (name === '' || taken.has(name.toLowerCase())) continue;
    taken.add(name.toLowerCase());
    commands.push({
      name,
      about: command.description ?? '',
      off: null,
      run: () => null,
      program: { name: reported.program, fill: `/${name} ` },
    });
  }
  return { commands, known: true };
}
