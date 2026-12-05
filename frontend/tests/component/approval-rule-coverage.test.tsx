/** "Allow for this thread" says what it will cover: the commands by the words their parts begin with, edits in a
 * folder, the exact command; in the thread's rules list the same words. */
import { cleanup, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { matcherWords, OptionButtons } from '@/features/approvals/Harness';
import type { ApprovalMatcher, ApprovalOption } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { show } from './support';

afterEach(async () => { cleanup(); await setLocale('en'); });

const CWD = '/work/env1/walk-demo';
const matchers: { rule: ApprovalMatcher; en: string; zh: string }[] = [
  { rule: { type: 'command_parts', prefixes: [['cd'], ['node', '--test'], ['tail']], cwd: CWD }, en: `\`cd\`, \`node --test\`, \`tail\` commands in ${CWD}`, zh: `\`cd\`, \`node --test\`, \`tail\` 命令，在 ${CWD} 中` },
  { rule: { type: 'file_changes', root: CWD }, en: `Edits in ${CWD}`, zh: `在 ${CWD} 中的编辑` },
  { rule: { type: 'command_exact', command: 'cat > src/a.js <<\'EOF\'', cwd: CWD }, en: `Exactly cat > src/a.js <<'EOF', in ${CWD}`, zh: `正是 cat > src/a.js <<'EOF'，在 ${CWD} 中` },
  { rule: { type: 'command_prefix', argv: ['cargo', 'test'], cwd: CWD }, en: `Commands that begin with cargo test, in ${CWD}`, zh: `以 cargo test 开头的命令，在 ${CWD} 中` },
];
const offering = (rule: ApprovalMatcher): ApprovalOption[] => [
  { id: 'allow_once', label: 'Allow once', style: 'allow', scope: 'once', rule: null },
  { id: 'allow_thread', label: 'Allow for this thread', style: 'allow', scope: 'thread', rule },
  { id: 'deny', label: 'Deny', style: 'deny', scope: null, rule: null },
];

for (const locale of ['en', 'zh-CN'] as const) for (const { rule, en, zh } of matchers) {
  const words = locale === 'en' ? en : zh;
  it(`words a ${rule.type} rule exactly (${locale})`, async () => {
    await setLocale(locale);
    expect(matcherWords(rule, i18n.t)).toBe(words);
    // A list of requests names it in a line above the buttons.
    const { unmount } = show(<OptionButtons options={offering(rule)} disabled={false} pressed={null} onChoose={vi.fn()} />);
    expect(screen.getByText(words)).toBeVisible();
    unmount();
    // The docked card keeps its buttons compact and tells the coverage in the button's own tooltip.
    show(<OptionButtons compact options={offering(rule)} disabled={false} pressed={null} onChoose={vi.fn()} />);
    expect(screen.queryByText(words)).toBeNull();
    expect(screen.getByRole('button', { name: i18n.t('approvals.allowThread') })).toHaveAttribute('title', `${i18n.t('approvals.allowThread')} · ${words}`);
  });
}
