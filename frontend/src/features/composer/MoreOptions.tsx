/** The controls of a phone's composer row that give way to "More options": the environment, the agent, the effort, Plan and the two helps.
 *
 * The row is `+`, the model, the approval mode, this button, then the context ring and Send. The same container query that wraps
 * the row today (`@max-sm/composer`) hides these controls in the row and shows this button; the list holds the controls themselves,
 * each with its own picker and its current value, so that nothing is a second copy of a choice. What needs the person (the Stop of
 * a running turn, the access and gone lines, the notices) is not one of them and stays where it is; a thread without an agent keeps
 * its "Choose an agent" in the row, since that is an act waiting for the person.
 */
import { SlidersHorizontal } from 'lucide-react';
import { type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';

import { ModelEffort } from '@/features/composer/ModelEffort';
import { UploadHelp } from '@/features/composer/UploadHelp';
import type { Thread } from '@/generated/api-types';
import { IconButton } from '@/ui/IconButton';
import { Popover } from '@/ui/Popover';

/** Hides a control of the row where the container is narrow (the same query the row already uses). */
export const FOLDS_NARROW = '@max-sm/composer:hidden';

/** The row's folding applies where the thread has an agent: one that has none keeps its way of choosing one in the row. */
export const foldsInNarrow = (thread: Thread): boolean => thread.binding !== null;

function Row({ label, children }: { label: string; children: ReactNode }) {
  return <div className="flex min-w-0 items-center justify-between gap-3 px-1 py-0.5">
    <span className="shrink-0 text-sm text-text-muted">{label}</span>
    <span className="flex min-w-0 items-center justify-end gap-1">{children}</span>
  </div>;
}

export function MoreOptions({ thread, where, agent, plan, readOnly }: { thread: Thread; where: ReactNode; agent: ReactNode; plan: ReactNode; readOnly: boolean }) {
  const { t } = useTranslation();
  const name = t('composer.more.label');
  return <span className={`hidden shrink-0 @max-sm/composer:inline-flex`} data-composer-control="more">
    <Popover label={name} side="top" align="end" className="w-[min(20rem,calc(100vw-2rem))] p-2"
      trigger={<IconButton size="sm" label={name} icon={<SlidersHorizontal aria-hidden />} />}>
      <div className="flex min-w-0 flex-col gap-1" data-more-options>
        {where !== null && <Row label={t('composer.more.environment')}>{where}</Row>}
        <Row label={t('composer.row.agentName')}>{agent}</Row>
        <EffortRow thread={thread} readOnly={readOnly} />
        {plan !== undefined && <div className="flex min-w-0 items-center px-1" data-more-plan>{plan}</div>}
        <Row label={t('composer.more.attachments')}><UploadHelp topic="message-files" /></Row>
      </div>
    </Popover>
  </span>;
}

function EffortRow({ thread, readOnly }: { thread: Thread; readOnly: boolean }) {
  const { t } = useTranslation();
  return <div className="flex min-w-0 items-center justify-between gap-3 px-1 py-0.5 not-has-[[data-composer-chip]]:hidden" data-more-effort>
    <span className="shrink-0 text-sm text-text-muted">{t('composer.effort.title')}</span>
    <span className="flex min-w-0 items-center justify-end gap-1"><ModelEffort thread={thread} variant="composer" compact only="effort" readOnly={readOnly} /></span>
  </div>;
}
