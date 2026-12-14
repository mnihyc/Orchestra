/** The next turn's controls beside its message: attachments, location, binding, model, effort, speed and access program, permission mode, context and delivery, each a compact control of its own. */
import { useCompactControls } from '@/features/workbench/Narrow';
import { cx } from '@/ui/cx';
import { type CSSProperties, type ReactNode, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { ApprovalModePicker, ConfinementPicker } from '@/features/composer/ApprovalMode';
import { GoneLine } from '@/features/composer/GoneLine';
import { forceLabel, type SpeedOrAccess } from '@/features/composer/modelState';
import { ModelEffort } from '@/features/composer/ModelEffort';
import { useRunsWith } from '@/features/composer/runsWith';
import { effortDisplayName, modelDisplayName } from '@/features/models/names';
import { ThreadAgentChip } from '@/features/composer/ThreadAgent';
import { WhereChip } from '@/features/thread/WhereChip';
import { ThreadSetupDialog } from '@/features/start/ThreadSetupDialog';
import { ContextRing } from '@/features/usage/context/ContextRing';
import type { Thread, ThreadGone } from '@/generated/api-types';
import { holds } from '@/lib/permissions';
import { Button } from '@/ui/Button';
import { Tooltip } from '@/ui/Tooltip';
import { ComposerControlRow } from './ComposerFrame';

export interface ComposerControlsProps {
  thread: Thread;
  /** An explicitly read-only inspection; a live viewer instead keeps the native controls disabled. */
  readOnly?: boolean;
  attachment: ReactNode;
  model?: ReactNode;
  notices?: ReactNode;
  delivery?: ReactNode;
  /** The Plan switch, where the thread's agent program can plan. */
  plan?: ReactNode;
  /** One compact missing-access line inside the same controls row. */
  access?: ReactNode;
  /** What the thread runs with that is gone: said in the same one-line place, where no access line stands. */
  gone?: readonly ThreadGone[];
  /** Opens the model list, for the gone line's choice of another provider or model. */
  onChooseModel?: () => void;
  /** Where the box opens the context's list by a command of its own. */
  contextOpen?: boolean;
  onContextOpenChange?: (open: boolean) => void;
}

const NOTHING_GONE: readonly ThreadGone[] = [];

/** A cell that gives way where the row lacks room takes its button with it: the shared button keeps its width by itself, and a name longer than its cell would be drawn over the next control instead of being cut inside its own. */
const GIVES_WAY = '[&_button]:shrink';
const NAME_CELL = `inline-flex min-w-0 max-w-full ${GIVES_WAY}`;
/** On a phone the model's cell shares the second row with the mode and the delivery while it holds the model and its effort; where it also holds
 * the speed or an access program, or a line that says a read failed, it takes that row alone and the rest stands in a third, so that no choice is cut to a letter. */
const MODEL_ROW = '@max-sm/composer:has-[[data-composer-chip=speed]]:basis-full @max-sm/composer:has-[[data-composer-chip=access]]:basis-full has-[[role=alert]]:basis-full';

/** On a phone the environment and the agent share the first row by the length of their words, each from no width of its own, so that what is cut in its middle is measured in a place that does not depend on it. */
const PHONE_SHARE = '@max-sm/composer:flex-[var(--share)_1_0%] @max-sm/composer:[&>*]:w-full @max-sm/composer:[&_button]:w-full @max-sm/composer:[&_button]:justify-start @max-sm/composer:[&_[data-composer-chip]]:w-full @max-sm/composer:[&_[data-composer-chip]]:max-w-none @max-sm/composer:[&_button]:max-w-none @max-sm/composer:empty:hidden';
const shareOf = (words: string): CSSProperties => ({ '--share': Array.from(words).length + 4 }) as CSSProperties;

/** Compact controls wrap within their pane; full values stay on focus/hover and delivery stays together. */
export function ComposerControls({ thread, readOnly = false, attachment, model, notices, delivery, plan, access, gone = NOTHING_GONE, onChooseModel, contextOpen, onContextOpenChange }: ComposerControlsProps) {
  const compact = useCompactControls();
  const { t } = useTranslation();
  const [settingUp, setSettingUp] = useState(false);
  const mayDrive = holds(thread.access, 'thread.interact');
  const canBind = !readOnly && mayDrive && !thread.archived && thread.side_of === null && thread.lock === null && holds(thread.access, 'thread.manage');
  const bindingReason = readOnly || !mayDrive ? t('composer.row.readOnly') : thread.archived ? t('composer.row.archived')
    : thread.side_of !== null ? t('composer.row.sideBinding') : !holds(thread.access, 'thread.manage') ? t('composer.row.bindingReadOnly', { who: thread.owner.display_name }) : thread.lock !== null ? t('threadMove.jobMustEnd') : undefined;
  if (readOnly) return <ReadOnlyComposerControls />;
  if (thread.program?.id === 'orch') return <ComposerControlRow label={t('composer.row.label')}>
    {access !== undefined && <div className="min-w-0 basis-full">{access}</div>}
    <span className="inline-flex shrink-0 self-start" data-composer-control="attach">{attachment}</span>
    <Tooltip content={t('ask.threadProgramDescription')}><span tabIndex={0} className="min-w-0 text-sm text-text-muted" data-composer-control="program">{t('ask.threadProgram')}</span></Tooltip>
    {model}
    <div className="ml-auto flex shrink-0 items-center gap-2" data-composer-delivery>{notices}<span data-composer-control="context"><ContextRing thread={thread} side="top" readOnly={!mayDrive} /></span><span data-composer-control="send">{delivery}</span></div>
  </ComposerControlRow>;
  const line = access ?? (gone.length > 0 ? <GoneLine thread={thread} gone={gone} canChange={canBind && onChooseModel !== undefined} reason={bindingReason} onChooseModel={() => onChooseModel?.()} /> : undefined);
  return <><ComposerControlRow label={t('composer.row.label')}>
    {line !== undefined && <div className="min-w-0 basis-full">{line}</div>}
    {/* On a phone the first group gives way to the row (`contents`): `+`, the environment and the agent stand in the first row, and a break (`data-phone-break`) opens the second, which holds the rest in their own order. */}
    <div className="flex min-w-0 flex-[1_1_auto] items-start gap-1 has-[[data-composer-chip=access]]:flex-wrap has-[[role=alert]]:flex-wrap @max-sm/composer:contents">
      <span className="inline-flex shrink-0 self-start @max-sm/composer:order-1" data-composer-control="attach">{attachment}</span>
      <span className={cx(NAME_CELL, PHONE_SHARE, '@max-sm/composer:order-2')} style={shareOf(thread.environment === null ? '' : thread.directory === '' ? thread.environment.name : `${thread.environment.name} · ${thread.directory}`)} data-composer-control="where"><WhereChip thread={thread} /></span>
      <span className={cx(NAME_CELL, PHONE_SHARE, '@max-sm/composer:order-3')} style={shareOf(thread.binding?.agent.name ?? t('composer.row.unbound'))} data-composer-control="agent"><ThreadAgentChip thread={thread} canBind={canBind} reason={bindingReason} onSetUp={() => setSettingUp(true)} /></span>
      <span className={cx('min-w-0 max-w-full flex-[1_1_auto] @max-sm/composer:order-5 @max-sm/composer:min-w-20 @max-sm/composer:flex-[1_1_0%]', MODEL_ROW, GIVES_WAY)} data-composer-control="model">{model ?? <ModelEffort thread={thread} variant="composer" compact readOnly={!mayDrive} />}</span>
    </div>
    <span className="hidden @max-sm/composer:order-4 @max-sm/composer:block @max-sm/composer:h-0 @max-sm/composer:basis-full" aria-hidden data-phone-break />
    <span className="min-w-0 max-w-full @max-sm/composer:order-6 @max-sm/composer:[&_button]:px-1.5" data-composer-control="mode"><ApprovalModePicker thread={thread} readOnly={!mayDrive} sandbox={<ConfinementPicker thread={thread} readOnly={!mayDrive} />} /></span>
    {plan !== undefined && <span className="shrink-0 @max-sm/composer:order-7" data-composer-control="plan">{plan}</span>}
    <div className={cx('ml-auto flex shrink-0 items-center @max-sm/composer:order-8', compact ? 'gap-1' : 'gap-2')} data-composer-delivery>
      {notices}
      <span className="@max-sm/composer:[&_[data-context-ring]>span]:hidden [&_[data-context-ring]]:min-h-(--control-sm)" data-composer-control="context"><ContextRing thread={thread} side="top" readOnly={!mayDrive} {...(contextOpen === undefined ? {} : { open: contextOpen })} {...(onContextOpenChange === undefined ? {} : { onOpenChange: onContextOpenChange })} /></span>
      <span data-composer-control="send">{delivery ?? <Button size="sm" variant="primary" disabled>{t(thread.state === 'running' || thread.state === 'waiting_approval' ? 'composer.stop' : 'composer.send')}</Button>}</span>
    </div>
  </ComposerControlRow>{settingUp && canBind && <ThreadSetupDialog thread={thread} onClose={() => setSettingUp(false)} />}</>;
}

/** An explicitly read-only inspection keeps its existing notice. */
export function ReadOnlyComposerControls() {
  const { t } = useTranslation();
  return <p role="status" className="text-sm text-text-muted">{t('composer.row.readOnly')}</p>;
}

/** One thing a thread runs with, in the words its control has, for a thread that is only looked at. It cannot be pressed. */
function StaticChip({ what, value, control, title }: { what: string; value: string; control: string; title?: string }) {
  const { t } = useTranslation();
  return <span className="inline-flex min-h-(--control-sm) max-w-(--chip-width) min-w-0 items-center truncate rounded-md px-2 text-sm text-text-muted" data-readonly-chip={control}
    title={title === undefined ? t('composer.chip.value', { what, value }) : `${t('composer.chip.value', { what, value })} · ${title}`}>{value}</span>;
}

/**
 * What a thread runs with, where it has no box of its own to show it: an archived thread, and one that is read at an earlier
 * point of its history. The same things in the same order as the box's controls (location, agent, model, effort, speed and
 * access program, then the context figure), none of them to be changed. The provider is the model's, told on hover.
 */
export function ThreadRunsLine({ thread }: { thread: Thread }) {
  const { t } = useTranslation();
  const runs = useRunsWith(thread, false);
  const parameters = runs.parameters;
  const model = parameters?.model.options.find((option) => option.model_name === (parameters.model.value ?? thread.model));
  const effort = parameters?.effort.value ?? thread.effort;
  const speed = runs.states.find((state): state is SpeedOrAccess => state.kind === 'speed');
  const access = runs.states.find((state): state is SpeedOrAccess => state.kind === 'access');
  const speedWords = speed === undefined ? null : forceLabel(speed);
  const accessWords = access === undefined ? null : forceLabel(access);
  const name = thread.model === null ? '' : modelDisplayName(model?.display_name ?? thread.model_display);
  return <div role="group" aria-label={t('composer.row.runsWith')} className="flex min-w-0 flex-wrap items-center gap-1" data-runs-line>
    <WhereChip thread={thread} readOnly />
    {thread.binding !== null && <StaticChip what={t('composer.row.agentName')} value={thread.binding.agent.name} control="agent" />}
    {name !== '' && <StaticChip what={t('composer.model.chip')} value={name} control="model" {...(thread.binding === null ? {} : { title: thread.binding.provider.name })} />}
    {effort !== null && <StaticChip what={t('composer.effort.title')} value={effortDisplayName(effort, t)} control="effort" />}
    {speedWords !== null && <StaticChip what={t('composer.model.speed.title')} value={speedWords} control="speed" />}
    {accessWords !== null && <StaticChip what={t('composer.model.access.title')} value={accessWords} control="access" />}
    <span className="ml-auto" data-readonly-chip="context"><ContextRing thread={thread} side="top" readOnly /></span>
  </div>;
}
